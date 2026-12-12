// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

// ElageR Kamera: the live camera picture of an ElageR workstation in a VS Code view,
// e.g. next to the Claude chat. The extension host does all HTTP (token from the
// SecretStorage); the webview only shows pictures it gets as data: URLs.

const vscode = require('vscode');
const crypto = require('crypto');
const { StreamGroup, socketPathFor, privateSocketDir } = require('./lib/single');
const { fetchTabs, defaultTab, mcpCall, imagesOf, runStream, HttpError } = require('./lib/elager');
const { viewHtml } = require('./lib/view');
const { safeName } = require('./lib/names');
const { ATTACH_GITIGNORE, attachLocation, storageDir, saveWithFallback, mentionUri, mentionProblem, isPicture, staleFiles } = require('./lib/attach');

const VIEW_ID = 'elagerKamera.view';
const SECRET_KEY = 'elagerKamera.token';
const SNAPSHOTS_KEEP = 20;
const TABS_REFRESH_MS = 10000;
/** a webview that does not confirm a picture this long gets the next one anyway */
const ACK_TIMEOUT_MS = 2000;
/** a hidden view keeps its stream this long (quick tab switches do not reconnect) */
const HIDDEN_GRACE_MS = 10000;

/**
 * @typedef {import('./lib/elager').CameraTab} CameraTab
 * @typedef {{ text: string, state: string }} Status
 */

function config() {
  const c = vscode.workspace.getConfiguration('elagerKamera');
  const client = c.get('client');
  return {
    url: String(c.get('url') || '').trim().replace(/\/+$/, ''),
    camera: String(c.get('camera') || 'all'),
    client: typeof client === 'number' && Number.isFinite(client) ? String(client) : '',
    maxFps: Math.max(1, Math.min(30, Number(c.get('maxFps')) || 30)),
  };
}

class KameraView {
  /** @param {vscode.ExtensionContext} context */
  constructor(context) {
    this.context = context;
    /** @type {vscode.WebviewView|null} */
    this.view = null;
    /** @type {StreamGroup|null} */
    this.group = null;
    this.groupKey = '';
    /** @type {CameraTab[]} */
    this.tabs = [];
    this.tabsError = '';
    /** station / camera chosen in the view (start: from the settings) */
    this.client = config().client;
    this.camera = config().camera;
    /** @type {Status} */
    this.status = { text: 'getrennt', state: 'idle' };
    this.role = 'idle';
    this.tokenSet = false;
    /** @type {string[]|null} frozen pictures shown instead of the live stream */
    this.held = null;
    /** @type {{ url: string, token: string, target: Record<string, any> }|null} where the pictures are held (to let go there) */
    this.heldAt = null;
    this.busy = '';
    // frame throttle: only the newest picture waits, none queue up
    /** @type {Buffer|null} */
    this.pending = null;
    this.inflight = false;
    this.lastSent = 0;
    /** @type {NodeJS.Timeout|null} */
    this.sendTimer = null;
    /** @type {NodeJS.Timeout|null} */
    this.ackTimer = null;
    /** @type {NodeJS.Timeout|null} */
    this.tabsTimer = null;
    /** @type {NodeJS.Timeout|null} */
    this.hideTimer = null;
  }

  async token() {
    return (await this.context.secrets.get(SECRET_KEY)) || undefined;
  }

  /**
   * @param {vscode.WebviewView} view
   */
  resolveWebviewView(view) {
    this.view = view;
    const nonce = crypto.randomBytes(16).toString('base64');
    view.webview.options = { enableScripts: true, localResourceRoots: [] };
    view.webview.html = viewHtml(view.webview.cspSource, nonce);
    view.webview.onDidReceiveMessage((m) => this.onMessage(m));
    view.onDidChangeVisibility(() => {
      if (this.hideTimer) clearTimeout(this.hideTimer);
      this.hideTimer = null;
      if (view.visible) {
        this.inflight = false;
        if (this.tabs.length) this.applySelection();
        void this.refreshTabs();
      } else {
        // nobody looks: stop the stream after a grace period (frees the server's viewer slot)
        this.hideTimer = setTimeout(() => {
          this.hideTimer = null;
          if (!this.view?.visible) this.stopGroup();
        }, HIDDEN_GRACE_MS);
      }
    });
    view.onDidDispose(() => {
      if (this.view !== view) return;
      this.view = null;
      void this.release(true);
      this.clearTimers();
      this.stopGroup();
    });
    if (this.tabsTimer) clearInterval(this.tabsTimer);
    this.tabsTimer = setInterval(() => {
      if (this.view?.visible) void this.refreshTabs();
    }, TABS_REFRESH_MS);
    void this.refreshTabs();
  }

  /** @param {any} m */
  onMessage(m) {
    switch (m?.type) {
      case 'ready':
        this.inflight = false;
        this.postState();
        if (this.held) this.post({ type: 'held', images: this.held });
        else if (this.group?.lastFrame) this.offerFrame(this.group.lastFrame);
        break;
      case 'ack':
        this.inflight = false;
        if (this.ackTimer) clearTimeout(this.ackTimer);
        this.ackTimer = null;
        this.scheduleSend();
        break;
      case 'client':
        this.client = String(m.value || '');
        this.camera = 'all';
        void this.release(true);
        this.applySelection();
        break;
      case 'camera':
        this.camera = String(m.value || 'all');
        this.applySelection();
        break;
      case 'snapshot':
        void this.snapshot();
        break;
      case 'release':
        void this.release(false);
        break;
      case 'ask':
        void askAi(this);
        break;
      case 'setToken':
        void vscode.commands.executeCommand('elagerKamera.setToken');
        break;
      case 'settings':
        void vscode.commands.executeCommand('workbench.action.openSettings', 'elagerKamera');
        break;
    }
  }

  /** @param {any} msg */
  post(msg) {
    return this.view ? this.view.webview.postMessage(msg) : Promise.resolve(false);
  }

  postState() {
    const cfg = config();
    this.post({
      type: 'state',
      status: this.status,
      role: this.role,
      tokenSet: this.tokenSet,
      url: cfg.url,
      tabs: this.tabs,
      tabsError: this.tabsError,
      client: this.client,
      camera: this.camera,
      held: !!this.held,
      busy: this.busy,
      notes: this.notes(),
    });
  }

  /** Warnings shown under the status. */
  notes() {
    const url = config().url;
    /** @type {string[]} */
    const out = [];
    if (url && !/^https:/i.test(url)) out.push('Achtung: unverschlüsselt (http)');
    if (this.group?.alone) out.push(`Livebild ohne Teilen mit anderen Fenstern: ${this.group.alone}`);
    return out;
  }

  clearTimers() {
    for (const t of [this.sendTimer, this.ackTimer, this.hideTimer]) if (t) clearTimeout(t);
    if (this.tabsTimer) clearInterval(this.tabsTimer);
    this.sendTimer = this.ackTimer = this.hideTimer = this.tabsTimer = null;
  }

  /** Window closes / extension stops: let held pictures go (best effort), stop everything. */
  async dispose() {
    this.clearTimers();
    this.stopGroup();
    await this.release(true);
  }

  /** Settings changed (or the token): start over with them. */
  async reload() {
    // held pictures are let go where they were held (old address, old station)
    void this.release(true);
    const cfg = config();
    this.client = cfg.client;
    this.camera = cfg.camera;
    this.stopGroup();
    await this.refreshTabs();
  }

  async refreshTabs() {
    const cfg = config();
    this.tokenSet = !!(await this.token());
    if (!this.view) return;
    if (!cfg.url) {
      this.tabs = [];
      this.tabsError = '';
      this.setStatus({ text: 'Adresse fehlt', state: 'error' });
      this.stopGroup();
      return this.postState();
    }
    const token = await this.token();
    if (!token) {
      this.tabs = [];
      this.tabsError = '';
      this.setStatus({ text: 'Token fehlt', state: 'error' });
      this.stopGroup();
      return this.postState();
    }
    try {
      this.tabs = await fetchTabs(cfg.url, token);
      this.tabsError = '';
    } catch (e) {
      const err = /** @type {HttpError} */ (e);
      this.tabsError = err.status === 401 ? '401 Token abgelehnt' : `getrennt: ${err.message}`;
      if (!this.group || this.status.state !== 'live') this.setStatus({ text: this.tabsError, state: 'error' });
      return this.postState();
    }
    this.applySelection();
  }

  /** Picks the station (pinned, chosen or default) and (re)joins the matching stream group. */
  applySelection() {
    const cfg = config();
    let tab = this.tabs.find((t) => String(t.client_id) === this.client);
    if (!tab && this.client && cfg.client === this.client) {
      // a station pinned in the settings stays the one shown, also while it is gone
      this.stopGroup();
      this.setStatus({ text: 'Arbeitsplatz nicht mehr verbunden', state: 'error' });
      return this.postState();
    }
    if (!tab) {
      tab = defaultTab(this.tabs);
      this.client = tab ? String(tab.client_id) : '';
    }
    if (!tab) {
      this.stopGroup();
      this.setStatus({ text: 'Keine Kamera eingeschaltet', state: 'error' });
      return this.postState();
    }
    if (this.camera !== 'all' && !(Number(this.camera) < (tab.cameras || []).length)) this.camera = 'all';
    // a hidden view starts no stream (one still running in its grace period may switch)
    if (!this.view?.visible && !this.group) return this.postState();
    this.startGroup(cfg.url, this.camera, this.client);
    this.postState();
  }

  /**
   * @param {string} url
   * @param {string} camera
   * @param {string} client
   */
  startGroup(url, camera, client) {
    const key = `${url}\n${camera}\n${client}`;
    if (this.group && this.groupKey === key) return;
    this.stopGroup();
    this.groupKey = key;
    // socket only in a directory of this user; without one: stream alone
    const where = process.platform === 'win32' ? { dir: '' } : privateSocketDir();
    const group = new StreamGroup({
      socketPath: where.dir === undefined ? null : socketPathFor(url, camera, client, process.platform === 'win32' ? { platform: 'win32' } : { dir: where.dir }),
      alone: where.error,
      startSource: (sink) => runStream({ url, camera, client, getToken: () => this.token() }, sink),
    });
    group.on('frame', (/** @type {Buffer} */ jpeg) => {
      if (this.group === group) this.offerFrame(jpeg);
    });
    group.on('status', (/** @type {Status} */ s) => {
      if (this.group === group) this.setStatus(s);
    });
    group.on('role', (/** @type {string} */ r) => {
      if (this.group !== group) return;
      this.role = r;
      if (r === 'follower') this.setStatus({ text: 'verbunden (über anderes Fenster)', state: 'connecting' });
      this.postState();
    });
    this.group = group;
    group.start();
  }

  stopGroup() {
    this.group?.stop();
    this.group = null;
    this.groupKey = '';
    this.role = 'idle';
    this.pending = null;
  }

  /** @param {Status} s */
  setStatus(s) {
    this.status = s;
    this.post({ type: 'status', status: s, role: this.role });
  }

  /** @param {Buffer} jpeg */
  offerFrame(jpeg) {
    this.pending = jpeg;
    this.scheduleSend();
  }

  /** Sends the newest picture once the webview showed the last one and maxFps allows. */
  scheduleSend() {
    if (!this.pending || this.inflight || this.sendTimer || this.held || !this.view?.visible) return;
    const wait = this.lastSent + 1000 / config().maxFps - Date.now();
    if (wait > 0) {
      this.sendTimer = setTimeout(() => {
        this.sendTimer = null;
        this.scheduleSend();
      }, wait);
      return;
    }
    const jpeg = this.pending;
    this.pending = null;
    this.inflight = true;
    this.lastSent = Date.now();
    if (this.ackTimer) clearTimeout(this.ackTimer);
    this.ackTimer = setTimeout(() => {
      this.ackTimer = null;
      this.inflight = false;
      this.scheduleSend();
    }, ACK_TIMEOUT_MS);
    void this.post({ type: 'frame', data: `data:image/jpeg;base64,${jpeg.toString('base64')}` });
  }

  /** camera_snapshot / camera_hold arguments for the station and camera shown */
  target() {
    /** @type {Record<string, any>} */
    const a = {};
    if (this.client) a.client_id = Number(this.client);
    return a;
  }

  cameraArg() {
    return this.camera === 'all' ? {} : { camera: Number(this.camera) };
  }

  /**
   * @template T
   * @param {string} what
   * @param {() => Promise<T>} fn
   * @returns {Promise<T|undefined>}
   */
  async withBusy(what, fn) {
    this.busy = what;
    this.postState();
    try {
      return await fn();
    } catch (e) {
      const err = /** @type {HttpError} */ (e);
      void vscode.window.showErrorMessage(`ElageR Kamera: ${err.status === 401 ? '401 Token abgelehnt' : err.message}`);
      return undefined;
    } finally {
      this.busy = '';
      this.postState();
    }
  }

  /** Button Snapshot: freeze the pictures at the workstation and show the frozen ones. */
  async snapshot() {
    const cfg = config();
    const token = await this.token();
    if (!cfg.url || !token) return void vscode.window.showWarningMessage(cfg.url ? 'ElageR Kamera: Token fehlt' : 'ElageR Kamera: Adresse fehlt');
    const target = this.target();
    await this.withBusy('Snapshot …', async () => {
      await mcpCall(cfg.url, token, 'camera_hold', { hold: true, fresh: true, ...target });
      try {
        const content = await mcpCall(cfg.url, token, 'camera_snapshot', { format: 'jpeg', live: false, max_width: 1600, ...target, ...this.cameraArg() });
        const images = imagesOf(content).map((i) => `data:${i.mime};base64,${i.data}`);
        if (!images.length) throw new HttpError(0, 'Kein Bild erhalten');
        this.held = images;
        this.heldAt = { url: cfg.url, token, target };
        this.post({ type: 'held', images });
      } catch (e) {
        // held at the workstation but nothing to show here: let it go again
        await mcpCall(cfg.url, token, 'camera_hold', { hold: false, ...target }).catch(() => undefined);
        throw e;
      }
    });
  }

  /**
   * Button Freigeben: let the frozen pictures go, back to the live stream. Always at the
   * station (and server, with the token) where they were held, captured at Snapshot
   * time, not the one selected now.
   * @param {boolean} quiet
   * @param {{ url: string, token: string, target: Record<string, any> }|null} [at]
   */
  async release(quiet, at = this.heldAt) {
    if (!this.held) return;
    this.held = null;
    this.heldAt = null;
    this.post({ type: 'held', images: null });
    if (this.group?.lastFrame) this.offerFrame(this.group.lastFrame);
    if (!at?.url || !at.token) return;
    const call = () => mcpCall(at.url, at.token, 'camera_hold', { hold: false, ...at.target });
    if (quiet) await call().catch(() => undefined);
    else await this.withBusy('Freigeben …', call);
  }
}

/**
 * Button "KI fragen" / command "Bild an Claude anhängen": the picture of the camera shown
 * (one PNG per camera for "Alle Kameras") into files, then attached to the Claude Code
 * chat input (claude-vscode.addToChat) as mentions (@file), all in one call.
 * claude-vscode.addToChat refuses paths it cannot mention without throwing, so they are
 * handed over as file: URIs and checked beforehand (see lib/attach.js).
 * @param {KameraView} kv
 */
async function askAi(kv) {
  const cfg = config();
  const token = await kv.token();
  if (!cfg.url || !token) return void vscode.window.showWarningMessage(cfg.url ? 'ElageR Kamera: Token fehlt' : 'ElageR Kamera: Adresse fehlt');
  const commands = await vscode.commands.getCommands(true);
  const claude = commands.includes('claude-vscode.addToChat');
  const storage = storageDir(kv.context.globalStorageUri, vscode.Uri.joinPath);
  // without Claude Code the pictures do not belong in the workspace
  const where = claude
    ? attachLocation(vscode.workspace.workspaceFolders, kv.context.globalStorageUri, vscode.Uri.joinPath, vscode.env.remoteName)
    : { dir: storage, inWorkspace: false };
  const saved = await kv.withBusy('Bild für die KI …', async () => {
    const content = await mcpCall(cfg.url, token, 'camera_snapshot', { format: 'png', live: !kv.held, max_width: 1600, ...kv.target(), ...kv.cameraArg() });
    const images = imagesOf(content);
    if (!images.length) throw new HttpError(0, 'Kein Bild erhalten');
    const names = pictureNames(kv, content, images.length);
    return saveWithFallback(where, storage, (dir, inWorkspace) => saveSnapshots(dir, images, names, inWorkspace));
  });
  if (!saved?.files.length) return;
  if (saved.fallbackError) {
    void vscode.window.showWarningMessage(
      `ElageR Kamera: Ordner „.elager-kamera“ im Arbeitsbereich nicht beschreibbar (${saved.fallbackError.message}) – Bild liegt im Speicher der Erweiterung.`,
    );
  }
  const files = saved.files.map((f) => mentionUri(f, vscode.Uri.file));
  const paths = files.map((f) => f.fsPath).join(', ');
  if (!claude) return void offerOpen(`Claude Code ist nicht installiert. Kamerabild gespeichert unter: ${paths}`, files[0]);
  const problem = files.map(mentionProblem).find((p) => p);
  if (problem) return void offerOpen(`Claude Code kann das Kamerabild nicht anhängen (${problem}). Gespeichert unter: ${paths}`, files[0]);
  try {
    await vscode.commands.executeCommand('claude-vscode.addToChat', files[0], files);
    if (commands.includes('claude-vscode.focus')) await vscode.commands.executeCommand('claude-vscode.focus');
    void vscode.window.showInformationMessage(
      files.length > 1 ? `${files.length} Kamerabilder an den Claude-Chat angehängt – jetzt die Frage stellen.` : 'Kamerabild an den Claude-Chat angehängt – jetzt die Frage stellen.',
    );
  } catch (e) {
    void vscode.window.showErrorMessage(`ElageR Kamera: Anhängen an den Claude-Chat fehlgeschlagen (${/** @type {Error} */ (e).message}). Bild: ${files[0].fsPath}`);
  }
}

/**
 * Info message with the button "Bild öffnen" for the saved picture.
 * @param {string} message
 * @param {vscode.Uri} file
 */
async function offerOpen(message, file) {
  const open = 'Bild öffnen';
  const pick = await vscode.window.showInformationMessage(message, open);
  if (pick === open) void vscode.commands.executeCommand('vscode.open', file);
}

/**
 * Camera names for the pictures of a camera_snapshot answer: from the answer itself
 * ({cameras: [...]}), else from the station's camera list.
 * @param {KameraView} kv
 * @param {Array<{type: string, text?: string}>} content
 * @param {number} count
 * @returns {string[]}
 */
function pictureNames(kv, content, count) {
  try {
    const j = JSON.parse(content.find((c) => c.type === 'text')?.text || '{}');
    if (Array.isArray(j.cameras) && j.cameras.length === count) return j.cameras.map(String);
  } catch { /* fall back */ }
  const tab = kv.tabs.find((t) => String(t.client_id) === kv.client);
  const names = tab?.cameras || [];
  if (kv.camera !== 'all' && count === 1) return [names[Number(kv.camera)] || `Kamera-${Number(kv.camera) + 1}`];
  return Array.from({ length: count }, (_, i) => (names.length === count ? names[i] : `Kamera-${i + 1}`));
}

/**
 * Writes the pictures to <dir>/<camera>_<HH-MM-SS>.png and keeps only the newest
 * SNAPSHOTS_KEEP pictures there. A folder inside the workspace gets a .gitignore
 * ignoring everything in it (written when missing).
 * @param {vscode.Uri} dir
 * @param {Array<{data: string, mime: string}>} images
 * @param {string[]} names camera name per picture
 * @param {boolean} inWorkspace
 */
async function saveSnapshots(dir, images, names, inWorkspace) {
  await vscode.workspace.fs.createDirectory(dir);
  const exists = async (/** @type {vscode.Uri} */ u) => vscode.workspace.fs.stat(u).then(() => true, () => false);
  if (inWorkspace) {
    const ignore = vscode.Uri.joinPath(dir, '.gitignore');
    if (!(await exists(ignore))) await vscode.workspace.fs.writeFile(ignore, Buffer.from(ATTACH_GITIGNORE, 'utf8'));
  }
  const now = new Date();
  const time = [now.getHours(), now.getMinutes(), now.getSeconds()].map((n) => String(n).padStart(2, '0')).join('-');
  /** @type {vscode.Uri[]} */
  const out = [];
  for (const [i, img] of images.entries()) {
    const ext = img.mime === 'image/png' ? 'png' : 'jpg';
    const base = `${safeName(names[i] || `Kamera-${i + 1}`)}_${time}`;
    let uri = vscode.Uri.joinPath(dir, `${base}.${ext}`);
    for (let n = 2; (await exists(uri)) || out.some((o) => o.path === uri.path); n++) uri = vscode.Uri.joinPath(dir, `${base}-${n}.${ext}`);
    await vscode.workspace.fs.writeFile(uri, Buffer.from(img.data, 'base64'));
    out.push(uri);
  }
  // keep the newest pictures (by modification time); the pictures are written, so a
  // failing listing is no reason to save them elsewhere
  /** @type {Array<{ key: string, mtime: number, item: vscode.Uri }>} */
  const files = [];
  const entries = await vscode.workspace.fs.readDirectory(dir).then((e) => e, () => []);
  for (const [name, type] of entries) {
    if (type !== vscode.FileType.File || !isPicture(name)) continue;
    const uri = vscode.Uri.joinPath(dir, name);
    const st = await vscode.workspace.fs.stat(uri).then((s) => s, () => null);
    if (st) files.push({ key: uri.path, mtime: st.mtime, item: uri });
  }
  for (const uri of staleFiles(files, SNAPSHOTS_KEEP, out.map((o) => o.path))) {
    await vscode.workspace.fs.delete(uri).then(undefined, () => undefined);
  }
  return out;
}

/** @param {vscode.ExtensionContext} context */
function activate(context) {
  const kv = new KameraView(context);
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(VIEW_ID, kv),
    vscode.commands.registerCommand('elagerKamera.open', async () => {
      await vscode.commands.executeCommand(`${VIEW_ID}.focus`);
    }),
    vscode.commands.registerCommand('elagerKamera.attach', () => askAi(kv)),
    vscode.commands.registerCommand('elagerKamera.setToken', async () => {
      const value = await vscode.window.showInputBox({
        title: 'ElageR Kamera: Token eintragen',
        prompt: 'ElageR-API-Token (wie in den ElageR-Einstellungen). Es wird im Schlüsselbund von VS Code gespeichert.',
        password: true,
        ignoreFocusOut: true,
        validateInput: (v) => (v.trim() ? undefined : 'Token darf nicht leer sein'),
      });
      if (value === undefined) return;
      await context.secrets.store(SECRET_KEY, value.trim());
      void vscode.window.showInformationMessage('ElageR Kamera: Token gespeichert.');
    }),
    vscode.commands.registerCommand('elagerKamera.clearToken', async () => {
      await context.secrets.delete(SECRET_KEY);
      void vscode.window.showInformationMessage('ElageR Kamera: Token gelöscht.');
    }),
    context.secrets.onDidChange((e) => {
      if (e.key === SECRET_KEY) void kv.reload();
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration('elagerKamera')) void kv.reload();
    }),
    { dispose: () => void kv.dispose() },
  );
  active = kv;
}

/** @type {KameraView|null} */
let active = null;

/** Lets held pictures go (VS Code waits for the promise a short while) and stops the stream. */
function deactivate() {
  const kv = active;
  active = null;
  return kv?.dispose();
}

module.exports = { activate, deactivate };
