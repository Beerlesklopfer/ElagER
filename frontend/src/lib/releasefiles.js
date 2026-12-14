// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Files attached to releases (hardware revisions, firmware releases): build
// outputs that never go into a repository. The server keeps them outside the
// repositories (domain: src/releasefiles.rs).
import { api } from './api.js';
import { t } from './i18n.svelte.js';

// REST path of the files of a release (below /api)
export function filesPath(projectId, kind, refId) {
  return kind === 'fw' ? `/projects/${projectId}/firmware/releases/${refId}/files` : `/projects/${projectId}/revisions/${refId}/files`;
}

// Files of one release out of the project overview (GET /projects/{id}/release-files)
export function filesOf(overview, kind, refId) {
  return (overview?.files ?? []).filter((f) => f.kind === kind && f.ref_id === refId);
}

export function fileSize(b) {
  if (b >= 1073741824) return `${(b / 1073741824).toFixed(2)} GiB`;
  if (b >= 1048576) return `${(b / 1048576).toFixed(1)} MiB`;
  if (b >= 1024) return `${Math.round(b / 1024)} KiB`;
  return `${b} B`;
}

// Checks the limits the server applies (it checks again), returns an error text or null.
// files: FileList/array; existing: files already attached; limits: the overview.
export function checkFiles(files, existing, limits) {
  const list = [...files];
  if (!list.length) return null;
  const fileMax = limits?.file_max ?? 256 * 1048576;
  const totalMax = limits?.total_max ?? 1073741824;
  const filesMax = limits?.files_max ?? 100;
  const big = list.find((f) => f.size > fileMax);
  if (big) return t('relfiles.too_big', { name: big.name, max: fileSize(fileMax) });
  const empty = list.find((f) => f.size === 0);
  if (empty) return t('relfiles.empty_file', { name: empty.name });
  const sum = list.reduce((s, f) => s + f.size, 0) + existing.reduce((s, f) => s + f.size, 0);
  if (sum > totalMax) return t('relfiles.total_too_big', { max: fileSize(totalMax) });
  if (list.length + existing.length > filesMax) return t('relfiles.too_many', { n: filesMax });
  const taken = new Set(existing.map((f) => f.name.toLowerCase()));
  for (const f of list) {
    const l = f.name.toLowerCase();
    if (taken.has(l)) return t('relfiles.duplicate', { name: f.name });
    taken.add(l);
  }
  return null;
}

// Uploads files to a release (one request, all or nothing); onProgress(0..1)
export function uploadFiles(projectId, kind, refId, files, { note = '', onProgress = null } = {}) {
  const form = new FormData();
  if (note) form.append('note', note);
  for (const f of files) form.append('file', f, f.name);
  return api.uploadForm(filesPath(projectId, kind, refId), form, onProgress);
}

async function save(path, name) {
  const res = await api.raw(path);
  const blob = await res.blob();
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 10000);
}

// Downloads one file (url from the server: /api/…)
export const downloadFile = (f) => save(f.url.replace(/^\/api/, ''), f.name);

// Downloads all files of a release as one ZIP
export const downloadZip = (projectId, kind, refId, name) => save(`${filesPath(projectId, kind, refId)}/zip`, name);

// with the checksum the list showed: a different file under the same ID is refused
export const deleteFile = (f) => api.del(`${f.url.replace(/^\/api/, '')}?sha256=${encodeURIComponent(f.sha256)}`);
