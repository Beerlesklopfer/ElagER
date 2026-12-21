// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// The camera the user picked as the main picture in the camera window, as the remote
// control reports it to the server (camera_snapshot and the live view default to it).

/**
 * The selected camera among the running ones: `{ index, name }` (index 0-based, in the
 * order of `names` = the reported `cameras`), or null when none runs.
 * @param {string[]} live device ids of the running cameras
 * @param {string|null} currentId device id of the camera shown big
 * @param {string[]} names names of the running cameras, same order as `live`
 */
export function selectedCamera(live, currentId, names) {
  const i = currentId == null ? -1 : live.indexOf(currentId);
  if (i < 0 || i >= names.length) return null;
  return { index: i, name: names[i] };
}

/** The state fields for the remote control: camera_selected, camera_selected_name (null: none). */
export function selectedFields(sel) {
  return { camera_selected: sel ? sel.index : null, camera_selected_name: sel ? sel.name : null };
}
