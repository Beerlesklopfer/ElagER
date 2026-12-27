// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Project folder as ZIP: the server unpacks it below its project root and links it
// to the project (projekt.Handbuch).
import { api } from './api.js';
import { app } from './app.svelte.js';
import { t } from './i18n.svelte.js';

// Largest ZIP the server takes (MiB), as in domain/projectzip.rs
export const ZIP_MAX_MB = 256;

// Whether the project counts as having a folder for the ZIP upload (then the GUI asks
// about replacing the link): an empty default folder below ProjektRoot (ordner_leer
// from GET /api/projects/{id}) does not, the ZIP is unpacked into it.
export function zipHasFolder(d) {
  return !!d?.projekt?.handbuch?.trim() && !d?.ordner_leer;
}

// Why the upload is not offered, or null when it is
export function zipBlocked() {
  const i = app.info;
  if (!i) return t('projectzip.not_configured');
  // project_zip_reason: why the configured folder is unusable (German, from the server)
  if (!i.project_zip_configured) return t('projectzip.not_configured') + (i.project_zip_reason ? ` (${i.project_zip_reason})` : '');
  if (!i.project_zip_enabled) return t('projectzip.not_allowed');
  return null;
}

// The folder "Projektordner anlegen" would create (ordner_vorschlag from GET
// /api/projects/{id}: set only for a top-level project without a folder and with
// ProjektRoot configured), or null when the button is not offered
export function folderSuggestion(d) {
  if (d?.projekt?.handbuch?.trim()) return null;
  return d?.ordner_vorschlag || null;
}

// "Projektordner anlegen": the server creates the empty default folder and links it
export function createProjectFolder(projectId) {
  return api.post(`/projects/${projectId}/folder`);
}

export function uploadProjectZip(projectId, file, { name = '', replaceLink = false, onProgress = null } = {}) {
  if (file.size > ZIP_MAX_MB * 1024 * 1024) return Promise.reject(new Error(t('projectzip.too_big', { mb: ZIP_MAX_MB })));
  const form = new FormData();
  if (name) form.append('name', name);
  if (replaceLink) form.append('replace_link', 'true');
  form.append('file', file, file.name);
  return api.uploadForm(`/projects/${projectId}/folder-zip`, form, onProgress);
}

const size = (b) => (b >= 1048576 ? `${(b / 1048576).toFixed(1)} MiB` : `${Math.max(1, Math.round(b / 1024))} KiB`);

// Result line for a toast
export function zipResultText(r) {
  const x = r?.extracted ?? {};
  let s = t('projectzip.done', { files: x.files ?? 0, size: size(x.bytes ?? 0), folder: x.folder ?? r?.handbuch ?? '' });
  if (x.skipped_count) s += t('projectzip.skipped', { n: x.skipped_count });
  return s;
}
