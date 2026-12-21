// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The choice of AI server and chat model in the chat column of the camera window
// (pure helpers, no state: tested with node --test).

const SEP = '\u001f';

/** Value of one entry of the selector: server and model in one string. */
export const choiceValue = (endpoint, model) => `${endpoint}${SEP}${model}`;

/** Server and model of a selector value. */
export function parseChoice(v) {
  const s = String(v ?? '');
  const i = s.indexOf(SEP);
  return i < 0 ? { endpoint: s, model: '' } : { endpoint: s.slice(0, i), model: s.slice(i + 1) };
}

const label = (m) => (m.name ? `${m.name} (${m.id})` : m.id);

/**
 * The selector's groups: one per server (all servers, Anthropic included), its chat models
 * as entries. A server without numbered models offers its chat model (`Modell`).
 * `isDefault` marks the server's chat model.
 */
export function choiceGroups(endpoints) {
  return (endpoints ?? []).map((ep) => {
    const models = ep.models?.length ? ep.models : ep.model ? [{ id: ep.model, name: '' }] : [];
    return {
      name: ep.name,
      typ: ep.typ ?? 'openai',
      options: models.map((m) => ({ value: choiceValue(ep.name, m.id), model: m.id, label: label(m), isDefault: m.id === ep.model })),
    };
  });
}

/**
 * What the chat in use is called ("Server · Modell"): the chosen model, else the server's
 * chat model; '' when the server is unknown.
 */
export function choiceLabel(endpoints, endpoint, model) {
  const ep = (endpoints ?? []).find((e) => e.name === endpoint) ?? (endpoints ?? [])[0];
  if (!ep) return '';
  const id = model || ep.model;
  const m = ep.models?.find((x) => x.id === id);
  return `${ep.name} · ${m ? label(m) : id}`;
}

/**
 * The choice after the list of servers was (re)loaded: the stored one if it still exists,
 * else the first server with its own chat model ('' = the server's chat model).
 */
export function validChoice(endpoints, endpoint, model) {
  const ep = (endpoints ?? []).find((e) => e.name === endpoint);
  if (!ep) return { endpoint: endpoints?.[0]?.name ?? '', model: '' };
  if (!model || model === ep.model || !ep.models?.some((m) => m.id === model)) return { endpoint, model: '' };
  return { endpoint, model };
}
