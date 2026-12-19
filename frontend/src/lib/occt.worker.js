// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Triangulates one STEP file with OpenCascade (occt-import-js, LGPL-2.1) off the
// main thread, so the page stays responsive. The page terminates the worker after
// the answer: that also frees the WebAssembly heap of OpenCascade.
import occtimportjs from 'occt-import-js';
import wasmUrl from 'occt-import-js/dist/occt-import-js.wasm?url';

self.onmessage = async (ev) => {
  try {
    const init = occtimportjs.default ?? occtimportjs;
    const occt = await init({ locateFile: () => wasmUrl });
    const res = occt.ReadStepFile(new Uint8Array(ev.data), { linearUnit: 'millimeter' });
    if (!res?.success) {
      self.postMessage({ ok: false });
      return;
    }
    const meshes = res.meshes.map((m) => ({
      position: new Float32Array(m.attributes.position.array),
      normal: m.attributes.normal ? new Float32Array(m.attributes.normal.array) : null,
      index: new Uint32Array(m.index.array),
      color: m.color ?? null,
    }));
    const transfer = meshes.flatMap((m) => [m.position.buffer, m.index.buffer, ...(m.normal ? [m.normal.buffer] : [])]);
    self.postMessage({ ok: true, meshes }, transfer);
  } catch (e) {
    self.postMessage({ ok: false, error: String(e?.message ?? e) });
  }
};
