'use strict';

// Only strings in tagged templates are markup. Treat server and model data as text.
class Markup {
  constructor(value) { this.value = value; }
  toString() { return this.value; }
}
function escaped(value) {
  if (value instanceof Markup) return value.value;
  if (Array.isArray(value)) return value.map(escaped).join('');
  return String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');
}
function html(parts, ...values) {
  return new Markup(parts.reduce((out, part, i) => out + part + escaped(values[i]), ''));
}
const $ = id => document.getElementById(id);
const pretty = value => String(value ?? '').replaceAll('_', ' ');
const options = (items, value) => items.map(item => {
  const [id, label] = Array.isArray(item) ? item : [item, pretty(item)];
  return html`<option value="${id}" ${id === value ? 'selected' : ''}>${label}</option>`;
});
const bulletList = items => html`<ul>${items.map(text => html`<li>${text}</li>`)}</ul>`;
const code = data => html`<pre tabindex="0">${JSON.stringify(data, null, 2)}</pre>`;
const detail = (label, content) => content ? html`<dt>${label}</dt><dd>${content}</dd>` : '';
const brief = (text, n = 90) => text.length > n ? text.slice(0, n) + '…' : text;
const factById = id => state.facts.find(f => f.id === id);
const decisionById = id => state.decisions.find(d => d.id === id);
const nameOf = id => brief(decisionById(id)?.objective || id);
const editor = $('editor');
let state = null;
let panel = 'decision';
let busy = false;
let retry = null;
let refreshJob;
let download;
let showAll = false;
let pendingPreviews;
const drafts = new Map();

function updateHint() {
  const mock = $('provider').value === 'mock';
  const mode = mock ? 'Local capture saves the full message as evidence without calling a model.'
    : `Your input and decision context go to ${$('provider').selectedOptions[0].textContent}.`;
  const temporary = state ? state.inline : $('temporary').checked;
  const storage = temporary ? 'This workspace lasts only in this tab.' : state ? 'Saved locally.' : 'Saved locally when you start.';
  const automatic = !mock && state && state.experiments?.settings?.enabled && !state.experiments.settings.require_approval;
  const recovery = temporary ? '' : ' This tab can recover unsent messages on reload.';
  $(state ? 'followInfo' : 'info').textContent = `${storage}${recovery} ${mode}${automatic ? ' Numerical experiments may run automatically.' : ''}`;
}
function clearError() {
  for (const el of [$('notice'), $('problem')]) {
    el.hidden = true;
    el.replaceChildren();
  }
}
function issue(message, stale = false) {
  const el = editor.open ? $('problem') : $('notice');
  el.hidden = false;
  el.innerHTML = html`${message}${stale ? html`<button data-refresh>Refresh decision</button>` : ''}`;
  if (editor.open) editor.scrollTop = 0;
  else el.scrollIntoView({block: 'nearest'});
}
function modal(title, content, wide = false) {
  clearError();
  $('editorTitle').textContent = title;
  editor.classList.toggle('wide', wide);
  $('content').innerHTML = content;
  if (!editor.open) editor.showModal();
  editor.scrollTop = 0;
  $('content').querySelector('[autofocus]')?.focus({preventScroll: true});
}
editor.addEventListener('cancel', event => {
  if (busy) event.preventDefault();
});
editor.addEventListener('close', () => {
  if (editor.open) return;
  if (download) URL.revokeObjectURL(download);
  download = null;
  $('content').replaceChildren();
  scheduleJobs();
});
$('close').onclick = () => editor.close();

// Hold the same operation ID across an uncertain retry. Never send an edit
// with a revision from a newer response paired with an older editor.
function context() {
  return state.inline ? {inline: state.inline} : {workspace_id: state.workspace_id};
}
async function post(payload, write = false) {
  if (write) {
    const key = JSON.stringify(payload);
    if (key !== retry?.key) retry = {key, id: crypto.randomUUID()};
    payload.operation_id = retry.id;
  }
  const response = await fetch('/api/decision', {
    method: 'POST', headers: {'Content-Type': 'application/json'},
    body: JSON.stringify(payload), cache: 'no-store', redirect: 'error'
  });
  const data = await response.json();
  if (!response.ok || data.error) {
    const stale = data.code === 'stale' || data.current_revision != null;
    const problem = new Error();
    problem.stale = stale;
    // Never echo provider diagnostics, subprocess output or arbitrary response bodies.
    if (data.code === 'canceled') {
      if (write) retry = null;
      problem.public = 'Canceled before saving. Your draft is still here.';
    }
    else if (stale) problem.public = 'This workspace changed elsewhere. Refresh and review the latest decision before editing.';
    else if (response.status === 413) problem.public = 'This request exceeds the local server’s size limit. Try a smaller file or a shorter excerpt.';
    else if (payload.action === 'investigate') problem.public = 'Check the project root and choose distinct relative paths to readable text files.';
    else if (payload.action === 'audit') problem.public = 'Could not load the workspace audit. Refresh and try again.';
    else if (payload.action === 'inspect') problem.public = 'Check the project directory, relative filename and line range of nonsensitive text.';
    else if (payload.action === 'import') problem.public = 'This file could not be imported. Choose a valid graph, session or portable workspace in JSON format.';
    else if (payload.action === 'bulk') problem.public = 'These notes could not be imported. Check the number and size of the notes, then try again.';
    else if (payload.action === 'import_result') problem.public = 'This job could not accept that result. Check its current status, source and excerpt.';
    else if (data.error?.includes('in use on another decision')) problem.public = 'This source ID already belongs to another decision. Check the source links or use a distinct ID. Your draft is still here.';
    else if (data.error?.includes('rejected after one repair')) problem.public = 'The proposed update did not pass validation. Nothing was applied. Try a shorter change, include the original units or switch providers. Your draft is still here.';
    else if (data.error?.includes('provider timed out')) problem.public = 'The provider timed out. Your draft is still here. Retry or switch providers.';
    else if (payload.provider) problem.public = 'The provider could not complete this request. Check the selected CLI and sign-in, or switch providers. Your draft is still here.';
    else if (data.code === 'busy') problem.public = 'The workspace is busy. Try again in a moment.';
    else if (data.code === 'not_found') problem.public = 'That workspace or decision is unavailable. Reopen it from the list.';
    else if (payload.action === 'undo') problem.public = 'There is no reversible edit available. Check the history.';
    else if (data.error?.includes('would depend on itself')) problem.public = 'That link would make the decision depend on itself. Remove the circular dependency.';
    else if (data.error?.includes('fresh ID')) problem.public = 'That decision ID belongs to an earlier decision. Use a different name.';
    else if (payload.action === 'experiment') problem.public = 'The job could not be submitted. Check the model, selected inputs, outcomes and workspace limits.';
    else if (payload.action === 'list') problem.public = 'Could not load recent decisions. Try again.';
    else problem.public = 'Studio could not apply this request. Check the values, links and limits, then try again.';
    throw problem;
  }
  if (write) retry = null;
  return data;
}
async function run(message, operation) {
  if (busy) return;
  busy = true;
  clearError();
  clearTimeout(refreshJob);
  const label = editor.open ? $('working') : $('pending');
  label.textContent = message;
  const controls = [...document.querySelectorAll('button:enabled, input:enabled, textarea:enabled, select:enabled')];
  controls.forEach(el => { el.disabled = true; });
  try {
    await operation();
  } catch (err) {
    issue(err.public || 'Studio could not confirm the result. Check the local server and retry with the same draft.', err.stale && state && !state.inline);
  } finally {
    label.textContent = '';
    controls.forEach(el => { el.disabled = false; });
    $('undo').disabled = state?.undo === null;
    busy = false;
    scheduleJobs();
  }
}
function fetchDecision(focus = state.focus) {
  return post({action: 'get', ...context(), decision_id: focus});
}
// Leave the original request connected until the server reports the winner
// of a race between cancellation and the final save.
async function requestTurn(payload) {
  const pending = $('pending');
  const started = Date.now();
  const request = post(payload, true);
  pending.innerHTML = html`<div class="row">
    <span><progress aria-label="Waiting for a decision"></progress><span id="turnStatus">Waiting for ${$('provider').selectedOptions[0].textContent}…</span>
    <span id="turnTime" aria-hidden="true"></span></span>
    <button id="stopTurn" class="danger">Cancel request</button></div>`;
  const button = $('stopTurn');
  const status = $('turnStatus');
  const time = $('turnTime');
  const timer = setInterval(() => {
    time.textContent = Math.floor((Date.now() - started) / 1000) + ' s';
  }, 1000);
  button.onclick = async () => {
    button.disabled = true;
    status.textContent = 'Requesting cancellation…';
    try {
      const answer = await post({action: 'cancel_turn', operation_id: payload.operation_id});
      status.textContent = answer.canceled ? 'Canceling…' : 'Waiting for the server to confirm the result…';
      button.disabled = answer.canceled;
    } catch {
      status.textContent = 'Could not confirm cancellation. Still waiting for the result…';
      button.disabled = false;
    }
  };
  try { return await request; }
  finally { clearInterval(timer); }
}
function edit(action, fields, done, message = 'Saving…') {
  return run(message, async () => {
    const base = state ? {...context(), revision: state.revision, decision_id: state.focus} : {};
    const payload = {action, ...base, ...fields};
    if (fields.patch) payload.intent = state.decision.intent || $('intent').value;
    const result = action === 'approve' || action === 'experiment'
      ? await launchJob(payload) : action === 'decide' && fields.provider && fields.provider !== 'mock'
        ? await requestTurn(payload) : await post(payload, true);
    if (result.preview) return offerPreviews([result], [], fields.text);
    if (!result.decision) {
      issue(result.clarification || 'Please add more detail to your draft.');
      return;
    }
    const hasNewJob = fields.provider && state && result.experiments?.jobs?.some(j => !jobs().some(previous => previous.id === j.id));
    if (fields.text) clearRecovery();
    done?.(result);
    if (hasNewJob) panel = 'experiments';
    show(result);
    if (['adopt', 'undo', 'correct', 'withdraw', 'commit', 'prioritize'].includes(action)) {
      window.scrollTo(0, 0);
      $('recommendation').focus({preventScroll: true});
    }
  });
}
function draftKey() { return state.workspace_id + '/' + state.focus; }
// Recover just the visible composer on reload. Never cache workspaces,
// editor contents, temporary sessions, or pending what-if previews.
function recoveryKey() {
  return 'prospector.draft.v1.' + (state ? draftKey() : 'new');
}
function messageKey(text) {
  const base = state ? {...context(), revision: state.revision, decision_id: state.focus} : {};
  return JSON.stringify({action: 'decide', ...base, text, intent: $('intent').value, provider: $('provider').value});
}
function clearRecovery() {
  try { sessionStorage.removeItem(recoveryKey()); } catch { /* Optional. */ }
}
function saveDraft() {
  if (pendingPreviews || (state ? state.inline : $('temporary').checked)) return;
  const text = $(state ? 'reply' : 'seed').value;
  if (!text.trim() || text.length > 32768) return clearRecovery();
  try {
    sessionStorage.setItem(recoveryKey(), JSON.stringify({
      text, revision: state?.revision, intent: $('intent').value,
      operation: retry?.key === messageKey(text) ? retry.id : null, provider: $('provider').value
    }));
  } catch { /* Storage is optional. */ }
}
$('reply').addEventListener('input', saveDraft);
window.addEventListener('pagehide', event => { if (!event.persisted) saveDraft(); });
function recoverDraft() {
  if (state?.inline) return;
  const box = $(state ? 'reply' : 'seed');
  try {
    const draft = JSON.parse(sessionStorage.getItem(recoveryKey()));
    sessionStorage.removeItem(recoveryKey());
    if (!draft || box.value || typeof draft.text !== 'string') return;
    box.value = draft.text;
    if ([...$('intent').options].some(o => o.value === draft.intent)) $('intent').value = draft.intent;
    if (draft.operation && draft.provider === $('provider').value && draft.revision === state?.revision)
      retry = {key: messageKey(draft.text), id: draft.operation};
    issue(draft.revision === state?.revision ? 'Recovered your message. Review it before sending.'
      : 'Recovered a message from an earlier revision. Check History before sending again.');
  } catch { /* Storage is optional. */ }
}
function updateAddress() {
  const url = new URL(location.href);
  url.search = '';
  if (state && !state.inline) {
    url.searchParams.set('workspace', state.workspace_id);
    url.searchParams.set('decision', state.focus);
  }
  if (url.href !== location.href) history.replaceState(null, '', url);
  const separate = !state || state.inline;
  for (const anchor of document.querySelectorAll('a[href^="/classic"]')) {
    anchor.href = '/classic' + url.search;
    anchor.title = separate ? 'Open a spatial canvas' : 'Expand this decision on the spatial canvas';
    anchor.firstChild.textContent = separate ? 'Spatial canvas ' : 'Expand map ';
  }
}
function show(result) {
  if (editor.open) editor.close();
  if (state) drafts.set(draftKey(), $('reply').value);
  const switchFocus = !state || result.focus !== state.focus || result.workspace_id !== state.workspace_id;
  if (switchFocus || state.revision !== result.revision) pendingPreviews = null;
  state = result;
  updateAddress();
  const d = state.decision;
  if (switchFocus) {
    panel = 'decision';
    showAll = false;
    $('reply').value = drafts.get(draftKey()) || '';
    if (d.intent) $('intent').value = d.intent;
  }
  $('start').hidden = true;
  $('workspace').hidden = $('compile').hidden = $('new').hidden = false;
  $('follow').querySelector('.tools').prepend($('preferences'));
  $('storage').textContent = `${state.inline ? 'Temporary' : 'Saved locally'} · Revision ${state.revision}`;
  $('focus').innerHTML = html`<span class="truncate">${d.objective}</span>
    <svg aria-hidden="true" viewBox="0 0 20 20"><path d="M5 8 10 13 15 8"/></svg>`;
  $('focus').title = d.objective;
  $('priority').textContent = d.priority ? 'Edit priority' : 'Set priority';
  $('commit').textContent = d.commitment ? 'Review commitment' : 'Commit decision';
  $('compare').textContent = d.menu ? 'Test new limits' : 'Compare changes';
  $('undo').disabled = state.undo === null;
  $('undo').title = state.undo ? 'Undo revision ' + state.undo.revision : 'Undo the last reversible edit';
  const waiting = jobs().filter(j => ['pending','running'].includes(j.status)).length;
  $('experiments').textContent = waiting ? `Experiments (${waiting})` : 'Experiments';
  $('answer').innerHTML = answer(state);
  $('detail').innerHTML = evidenceSummary(d);
  const ask = d.selection?.action;
  const asking = !state.clarification && ask?.kind === 'ask' && !d.selection.stop;
  $('question').textContent = state.clarification || (asking ? ask.text : '') || 'Continue the decision';
  const outcomes = asking ? ask.outcomes || [] : [];
  $('outcomes').innerHTML = outcomes.length ? html`
    ${outcomes.map(o => html`<button type="button" class="plain" data-reply="${o.label}">
      ${o.label}<small>${o.consequence || 'Effect unknown'}</small></button>`)}
    <button type="button" class="plain" data-reply="Neither. ">Neither, I have another option</button>` : '';
  $('announce').textContent = `${pretty(d.status)}. Revision ${state.revision}. ${state.clarification || $('recommendation').textContent}`;
  updateHint();
  inspect(panel);
  if (switchFocus) {
    window.scrollTo(0, 0);
    $('recommendation').focus({preventScroll: true});
    recoverDraft();
  }
  if (state.clarification) $('follow').scrollIntoView({block: 'center'});
}
async function recent() {
  const list = $('recent');
  list.innerHTML = html`<p class="muted">Loading recent decisions…</p>`;
  try {
    const data = await post({action: 'list'});
    list.innerHTML = data.workspaces.length ? html`<h2>Recent decisions</h2>
      ${data.workspaces.map(w => html`<button class="list-item" data-open="${w.id}" title="${w.goal}">
      <span class="truncate">${w.goal}</span><small>${new Date(w.updated).toLocaleDateString(undefined, {month:'short', day:'numeric'})} · r${w.revision}</small>
      </button>`)}` : '';
  } catch {
    list.innerHTML = html`<p>Recent decisions are unavailable. <button data-list>Try again</button></p>`;
  }
}
function home() {
  if (busy) return;
  if (!state) return $('seed').focus();
  if (state?.inline && !confirm('Leave this temporary workspace? The decision will be lost. Export it first if you need a copy.')) return;
  if (state?.inline) {
    for (const key of drafts.keys()) if (key.startsWith(state.workspace_id + '/')) drafts.delete(key);
    $('seed').value = '';
  }
  if (state && !state.inline) drafts.set(draftKey(), $('reply').value);
  clearTimeout(refreshJob);
  state = null;
  pendingPreviews = null;
  updateAddress();
  retry = null;
  clearError();
  $('start').hidden = false;
  $('workspace').hidden = $('compile').hidden = $('new').hidden = true;
  $('launch').querySelector('.tools').prepend($('preferences'));
  $('storage').textContent = $('reply').value = '';
  $('panel').replaceChildren();
  $('answer').replaceChildren();
  $('detail').replaceChildren();
  $('question').replaceChildren();
  $('outcomes').replaceChildren();
  $('focus').replaceChildren();
  $('focus').title = '';
  $('announce').textContent = '';
  updateHint();
  recent();
  $('seed').focus();
}
$('home').onclick = $('new').onclick = home;
// Refreshing the same tab should not silently switch Local capture back
// to a provider. Keep the selector separate from the workspace.
const providerKey = 'prospector.provider.v1';
try {
  const selected = sessionStorage.getItem(providerKey);
  if (selected && [...$('provider').options].some(o => o.value === selected)) $('provider').value = selected;
} catch { /* Browser storage may be disabled. The selector still works. */ }
$('temporary').onchange = updateHint;
$('provider').onchange = () => {
  try { sessionStorage.setItem(providerKey, $('provider').value); } catch { /* Current page only. */ }
  updateHint();
};
function readText(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = reader.onabort = reject;
    reader.onload = () => {
      try {
        const text = new TextDecoder('utf-8', {fatal: true}).decode(reader.result);
        if (text.includes('\0')) return reject(new Error());
        resolve(text);
      } catch (err) { reject(err); }
    };
    reader.readAsArrayBuffer(file);
  });
}
// Insert attachments as editable text. Only the normal submit action sends the
// draft, and only the separate bulk action treats line breaks as note boundaries.
async function attach(files) {
  if (!files.length || busy) return;
  const box = $(state ? 'reply' : 'seed');
  await run('Reading attachments…', async () => {
    if (files.some(file => !/\.(txt|md|markdown)$/i.test(file.name) && !['text/plain', 'text/markdown'].includes(file.type))) {
      return issue('Attach plain text or Markdown. To open a workspace, choose Import workspace on the start screen.');
    }
    if (files.reduce((size, file) => size + file.size, 0) > 32768) return issue('Attachments must fit in a 32 KiB message. Choose a smaller excerpt.');
    let parts;
    try { parts = await Promise.all(files.map(readText)); }
    catch { return issue('Could not read the attachment. Choose a UTF-8 text or Markdown file.'); }
    const combined = [box.value, ...parts].filter(Boolean).join('\n\n');
    if (new TextEncoder().encode(combined).length > 32768) return issue('The draft and attachments exceed 32 KiB. Add a shorter excerpt.');
    box.value = combined;
    $('announce').textContent = 'Text added to the draft. Review it before sending.';
  });
  box.focus();
}
$('attach').onclick = () => $('attachment').click();
$('attachment').onchange = event => {
  const files = Array.from(event.target.files);
  event.target.value = '';
  attach(files);
};
for (const composer of [$('launch'), $('follow')]) {
  composer.ondragover = event => {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault();
    composer.classList.add('dropping');
  };
  composer.ondragleave = () => composer.classList.remove('dropping');
  composer.ondrop = event => {
    composer.classList.remove('dropping');
    if (!event.dataTransfer.files.length) return;
    event.preventDefault();
    attach(Array.from(event.dataTransfer.files));
  };
  composer.onpaste = event => {
    if (!event.clipboardData?.files.length || event.clipboardData.types.includes('text/plain')) return;
    event.preventDefault();
    attach(Array.from(event.clipboardData.files));
  };
}
function bulkImport() {
  const box = $(state ? 'reply' : 'seed');
  const original = box.value;
  form('Import notes in bulk', html`<p>Each nonempty line becomes a separate note. No model is called.</p>
    ${!state ? html`<p class="muted">The first note names the decision. ${$('temporary').checked ? 'This workspace will be temporary.' : 'This creates a private workspace.'}</p>` : ''}
    <label>Notes<textarea name="notes" id="notes" rows="9" autofocus required>${original}</textarea></label>
    <p id="noteCount" aria-live="polite" class="muted"></p>`, 'Import notes', data => {
      const notes = lines(data.get('notes'));
      if (!notes.length) return issue('Add a note to import.');
      if (notes.length > 128 || notes.some(note => new TextEncoder().encode(note).length > 16384)) {
        return issue('Import up to 128 notes at a time, each no longer than 16 KiB.');
      }
      const fields = {notes};
      if (!state && $('temporary').checked) fields.temporary = true;
      edit('bulk', fields, () => {
        if (original === data.get('notes')) box.value = '';
        panel = 'sources';
      }, 'Importing notes…');
    });
  $('notes').oninput = () => {
    const count = lines($('notes').value).length;
    $('noteCount').textContent = count + ' of 128 notes';
  };
  $('notes').oninput();
}
$('import').onclick = () => $('importFile').click();
$('importFile').onchange = event => {
  const file = event.target.files[0];
  event.target.value = '';
  if (!file || state) return;
  if ($('temporary').checked && !confirm('Import creates a private workspace on this computer. Continue with a saved copy?')) return;
  run('Importing a private copy…', async () => {
    let legacy;
    try { legacy = JSON.parse(await readText(file)); }
    catch { return issue('Choose a valid JSON workspace, graph or session file. The original stays unchanged.'); }
    if (!legacy || Array.isArray(legacy) || typeof legacy !== 'object') return issue('Choose a JSON file containing one workspace, graph or session.');
    show(await post({action: 'import', legacy}, true));
  });
};
function submitText(event) {
  event.preventDefault();
  const box = state ? $('reply') : $('seed');
  if (!box.value.trim()) return issue('Enter a question or evidence to continue.');
  if (new TextEncoder().encode(box.value).length > 32768) return issue('This message exceeds 32 KiB. Send a shorter part first.');
  const fields = {text: box.value, intent: $('intent').value, provider: $('provider').value};
  if (!state && $('temporary').checked) fields.temporary = true;
  edit('decide', fields, result => {
    if (!result.clarification) box.value = '';
    window.scrollTo(0, 0);
  }, fields.provider === 'mock' ? 'Recording your input…' : 'Reviewing your decision…');
}
$('launch').onsubmit = $('follow').onsubmit = submitText;
$('respond').onclick = () => $('reply').focus();
for (const el of [$('seed'), $('reply')]) el.onkeydown = event => {
  if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.isComposing) el.form.requestSubmit();
};
window.addEventListener('beforeunload', event => {
  if (state?.inline || busy || $('reply').value || $('seed').value) {
    event.preventDefault();
    event.returnValue = true;
  }
});

// Keep check verdicts authoritative, including unsupported and missing evidence.
function predictionWarning(d, scope) {
  const results = d.claim_results || [];
  const claim = results.find(r => r.id === scope?.blocking_claim) || results.find(r => r.status === 'contradicted') || results.find(r => r.status === 'unresolved');
  if (!claim) return '';
  const text = d.claims?.find(c => c.id === claim.id)?.text || claim.id;
  return `Prediction ${claim.status} · ${brief(text, 140)}`;
}
function activeConflictsFor(fact, allFacts = state?.facts || []) {
  if (!fact || fact.withdrawn) return [];
  const active = new Map(allFacts.filter(f => !f.withdrawn).map(f => [f.id, f]));
  const superseded = new Set(allFacts.filter(f => !f.withdrawn && f.supersedes).map(f => f.supersedes));
  if (superseded.has(fact.id)) return [];
  const peers = new Set();
  for (const id of fact.conflicts_with || []) {
    if (active.has(id) && !superseded.has(id)) peers.add(id);
  }
  for (const other of active.values()) {
    if (other.id !== fact.id && !superseded.has(other.id) && (other.conflicts_with || []).includes(fact.id)) {
      peers.add(other.id);
    }
  }
  return [...peers].sort();
}
function impactLine(imp) {
  if (!imp) return '';
  const parts = [];
  if (imp.reopened?.length) parts.push(`${imp.reopened.length} reopened (${imp.reopened.slice(0, 4).join(', ')}${imp.reopened.length > 4 ? '…' : ''})`);
  if (imp.needs_review?.length) parts.push(`${imp.needs_review.length} commitment${imp.needs_review.length === 1 ? '' : 's'} need review`);
  if (imp.survived_commitments_count) parts.push(`${imp.survived_commitments_count} commitment${imp.survived_commitments_count === 1 ? '' : 's'} survived`);
  if (imp.unaffected_count) parts.push(`${imp.unaffected_count} unaffected`);
  return parts.length ? html`<p class="muted"><b>Impact</b> · ${parts.join(' · ')}</p>` : '';
}
function answer(snapshot) {
  const d = snapshot.decision;
  const latest = snapshot.changes.at(-1);
  const impact = latest?.revision > 1 && latest.affected.includes(d.id) && (latest.facts?.length || latest.affected.length > 1);
  const attention = d.stale || d.status === 'needs_review';
  const scope = snapshot.advice_support;
  const failed = (d.results || []).filter(r => r.status !== 'met' && (!scope || scope.checks.includes(r.id)));
  const comparison = !d.stale && (d.comparison?.summary || (d.witness && jointSummary(d.witness)));
  const applicable = !comparison && !d.stale && d.active_condition != null && d.recommendation;
  const failure = failed.find(r => r.status === 'failed') || failed[0];
  const leading = d.results?.find(r => r.id === snapshot.leading_check);
  const highlight = ((applicable || leading?.status !== 'met') && leading) || failure;
  const blocked = failure?.status === 'failed';
  const warning = predictionWarning(d, scope);
  const blocker = scope && !scope.blocking_claim ? '' : warning;
  const conflicts = (d.sources || []).flatMap(id => {
    const f = (snapshot.facts || []).find(item => item.id === id);
    const peers = activeConflictsFor(f, snapshot.facts);
    return peers.length ? [`${id} conflicts with ${peers.join(', ')}`] : [];
  });
  const lead = blocker || comparison || applicable || (failure ? blocked ? 'The current plan misses a requirement.' :
    'One requirement still needs evidence.'
    : attention ? d.results?.[0]?.summary || 'Review this decision before relying on it.'
    : d.recommendation || d.commitment || snapshot.answer || d.objective);
  return html`<h1 id="recommendation" tabindex="-1" class="${lead.length > 155 ? 'long' : ''}">${lead}</h1>
    ${conflicts.length ? html`<p class="warning">Unreconciled evidence conflict · ${conflicts.join('; ')}. <button class="link" data-inspect="sources">Review sources</button></p>` : ''}
    ${warning ? html`<button class="link" data-inspect="decision">${blocker ? 'Review predictions and supporting evidence' : warning + ' · Review separate prediction'}</button>`
      : attention ? html`<p class="warning">The decision changed. Review the current checks and any earlier commitments before relying on the advice.</p>` : ''}
    ${highlight && highlight.summary !== lead ? html`<p class="${highlight.status === 'met' ? 'ok' : 'flag'}"><b>${highlight.label} · ${pretty(highlight.status)}</b> ${highlight.summary}</p>` : ''}
    ${snapshot.verification_note ? html`<p class="muted">${snapshot.verification_note}</p>` : ''}
    ${impactLine(snapshot.impact)}
    ${impact ? html`<p class="muted">${latest.facts.length ? brief(latest.summary, 170) : ''} <button class="link" data-inspect="history">Review ${latest.affected.length} affected decision${latest.affected.length === 1 ? '' : 's'}</button></p>` : ''}
    ${!comparison && !attention && !failed.length && d.rationale ? html`<p id="rationale">${d.rationale}</p>` : ''}
    ${!comparison && !applicable && (attention || failure) && (d.recommendation || d.rationale) ?
      d.stale ? html`<details><summary>Review earlier advice</summary><p>${d.recommendation}</p><p>${d.rationale}</p></details>` :
        html`<p><b>Proposal for review</b> · ${d.recommendation || d.rationale}</p>` : ''}
    ${d.commitment ? html`<p><b>${d.status === 'needs_review' ? 'Earlier commitment' : 'Your commitment'}</b> · ${d.commitment}</p>` : ''}
    ${d.priority ? html`<p><b>Your priority</b> · ${d.priority}</p>` : ''}
    ${snapshot.answer && snapshot.answer !== lead ? html`<details><summary>Full response</summary>
      <p class="prose">${snapshot.answer}</p></details>` : ''}`;
}
function resultRow(r, d) {
  const rule = d.checks?.find(c => c.id === r.id)?.rule;
  return html`<details class="result">
    <summary class="${r.status === 'met' ? 'ok' : 'flag'}">${r.label} · ${pretty(r.status)}</summary>
    <p>${r.summary}</p>
    ${r.assumptions?.length ? bulletList(r.assumptions) : ''}
    ${r.limitations?.length ? bulletList(r.limitations) : ''}
    ${Object.entries(r.inputs || {}).map(([id, revision]) => {
      const f = factById(id);
      if (!f || f.revision !== revision) return html`<p class="flag">${id} · Revision ${revision} is no longer current</p>`;
      return html`<button class="link" data-fact="${id}">${id} · r${revision} · ${f.withdrawn ? 'withdrawn' : quantity(f) || f.text}</button>`;
    })}
    ${rule ? code(rule) : ''}
    ${r.detail || r.coverage ? code({detail: r.detail, coverage: r.coverage}) : ''}
    <button class="link" data-inspect="sources">Check sources</button>
  </details>`;
}
function totalTable(rows) {
  return html`<table><thead><tr><th scope="col">Resource</th><th scope="col">Total</th><th scope="col">Ceiling</th></tr></thead>
    <tbody>${rows.map(([label, amount, ceiling]) => html`<tr><th scope="row">${label}</th><td>${amount}</td><td>${ceiling}</td></tr>`)}</tbody></table>`;
}
function menuReport(d, expanded = false) {
  const report = d.comparison;
  if (!report) return '';
  const out = report.outcome;
  const bounds = report.range;
  const plans = bounds ? [
    ...(bounds.least && bounds.least.at !== bounds.most?.at ? [['Lowest use', bounds.least]] : []),
    ...(bounds.most ? [['Highest within limit', bounds.most]] : []),
    ...(bounds.next ? [['Next above limit', bounds.next]] : [])
  ] : out.kind === 'exact' ? [['Lowest use', out.best]]
    : out.kind === 'choice' ? [['Free choice', out.free], ['Require ' + out.require, out.required]]
    : [['No extra charge applies', out.safe], ['Before the extra charge', out.affected]];
  return html`<details class="result"${expanded ? " open" : ""}><summary>Compare designs · ${report.examined} examined</summary>
    ${d.stale ? html`<p class="flag">Previous comparison. Review the changed evidence first.</p>` : ''}
    <p>${report.summary}</p>
    ${report.funnel ? html`<p class="muted">Filter funnel · ${report.funnel.examined} examined → ${report.funnel.pairValid} pair-valid → ${report.funnel.feasible} feasible${report.optimalTies?.count > 1 ? ` · ${report.optimalTies.count} tied optimal` : ''}${report.runnerUp ? ` · runner-up ${report.runnerUp.objective} (gap ${report.runnerUp.gap}, ${report.runnerUp.count} tied)` : ''}</p>` : ''}
    ${report.verification ? html`<p class="ok">Independently checked all ${report.verification.examined} combinations against the supplied model. Input accuracy still needs review.</p>` : ''}
    ${d.menu?.locked?.length ? html`<p>Locked choices · ${d.menu.locked.join(', ')}</p>` : ''}
    ${plans.map(([label, plan]) => html`<div class="entry"><b>${label}</b>
      ${plan ? html`<p>${plan.options.join(' · ')}</p>
        ${totalTable(report.units.map((u,i) => [u, plan.totals[i], report.caps[i]]))}
        <p>Required ceiling · ${plan.limit} ${report.target} (increase of ${plan.increase})</p>` :
      html`<p>No change to ${report.target} alone can make this branch feasible.</p>`}
    </div>`)}
    ${out.kind === 'extra' ? html`<details><summary>Effect of an extra charge in ${out.unit}</summary>${code(out.steps)}</details>` : ''}
    ${d.menu?.support?.map(quote => html`<blockquote>${quote}</blockquote>`)}
    <details><summary>Costs and constraints</summary>${code(d.menu)}</details>
  </details>`;
}
function jointSummary(report) {
  const unit = report.witness?.totals.find(t => t.border_id === report.border_id)?.unit || '';
  const assumption = report.claim === 'optimistic' ? 'Using optimistic lower bounds, ' : 'Using modeled upper bounds, ';
  if (report.status === 'repaired') return `${assumption}${report.border_id} passes at ${report.passing_ceiling} ${unit}. It fails at ${report.nearest_failing_ceiling} ${unit}.`;
  if (report.status === 'already_feasible') return assumption + 'one design meets all limits.';
  return report.reasons[0] || `Joint check · ${pretty(report.status)}`;
}
function jointReport(d) {
  const report = d.witness;
  if (!report) return '';
  const w = report.witness;
  return html`<details class="result"><summary>Joint check · ${pretty(report.status)} · ${report.claim}</summary>
    ${d.stale ? html`<p class="flag">Earlier result. Review the changed evidence first.</p>` : ''}
    <p>${jointSummary(report)}</p>
    ${report.independent_minimum != null ? html`<p>Independent minimum for ${report.border_id} · ${report.independent_minimum} ${w?.totals.find(t => t.border_id === report.border_id)?.unit || ''}. This lower bound omits the other resource limits.</p>` : ''}
    <p>Model uses ${report.claim === 'robust' ? 'upper' : 'lower'} bounds. Original ceiling ${report.original_ceiling ?? 'unknown'}, step ${report.resolution}.</p>
    ${w ? html`<p>${Object.values(w.assignment).join(' · ')}</p>
      ${totalTable(w.totals.map(t => [t.border_id + ' (' + t.unit + ')', t.lower === t.upper ? t.lower : `${t.lower}–${t.upper}`, t.ceiling]))}` : ''}
    ${report.reasons.length ? bulletList(report.reasons) : ''}
    <details><summary>Claim and locks</summary>${code(d.joint)}</details>
  </details>`;
}
function evidenceSummary(d) {
  const alternatives = d.reasoning?.alternatives || [];
  const checks = d.results || [];
  const compare = alternativeButton(d);
  const other = d.selection?.action;
  const next = d.next_test || (other && !['recommend', 'ask'].includes(other.kind) ? other.text : '');
  const job = jobs().findLast(j => (!j.decision_id || j.decision_id === d.id) && (['pending','running'].includes(j.status) || j.revision === state.revision));
  return html`${menuReport(d)}${jointReport(d)}${checks.map(r => resultRow(r, d))}
    ${d.joint ? html`<button class="link" data-joint>Preview a joint limit</button>` : ''}
    <dl>${detail('Scope', d.scope || 'Scope still open')}
    ${detail('Alternatives', alternatives.length ? html`${bulletList(alternatives)}${compare}` : compare)}
    ${detail('Next test', next)}</dl>
    ${job ? html`<button class="link" data-inspect="experiments">${job.status === 'pending' ? 'Review proposed experiment' : 'View experiment · ' + pretty(job.status)}</button>` : ''}
    ${!checks.length && !d.comparison && !d.witness && d.sources.some(id => factById(id)?.value != null) ?
      html`<p class="muted">No formal checks yet. <button class="link" data-check>Add a check</button></p>` : ''}
    ${d.selection?.unknown_consequences?.length ? html`<p class="muted">Some consequences are still unknown. <button class="link" data-inspect="choices">Inspect choices</button></p>` : ''}`;
}
function quantity(f) {
  if (f.value == null) return '';
  const unit = f.unit === '1' ? '' : f.unit;
  return `${f.value}${f.upper == null ? '' : '–' + f.upper} ${unit}`.trim();
}
function inspect(name, scroll = false) {
  panel = name;
  $('changes').textContent = pendingPreviews ? 'History (' + pendingPreviews.trials.length + ')' : 'History';
  for (const el of document.querySelectorAll('[data-panel]')) el.setAttribute('aria-pressed', String(el.dataset.panel === panel));
  $('experiments').setAttribute('aria-pressed', String(panel === 'experiments'));
  const d = state.decision;
  const host = $('panel');
  boardObserver.disconnect();
  const views = {decision: decisionView, map: mapView, sources: sourcesView, choices: choicesView, history: historyView, experiments: jobsView};
  host.innerHTML = views[name](d);
  if ($('board')) {
    boardObserver.observe($('board'));
    drawMap();
  }
  if (scroll) {
    host.scrollTop = 0;
    $('inspect').scrollIntoView({block: 'nearest'});
  }
}
function decisionView(d) {
  const selected = d.selection?.action;
  const immediate = d.selection?.immediate;
  const step = immediate || selected;
  const review = d.stale || d.status === 'needs_review';
  const open = (d.owners || []).filter(o => o.status === 'open' && o.consequential);
  const alternative = d.reasoning?.alternatives?.[0];
  const next = review ? 'Review what changed before relying on the earlier plan.'
    : step && !['recommend', 'ask'].includes(step.kind) ? step.text
      : d.next_test || (selected?.kind === 'ask' ? 'Your answer will settle the open choice.' :
        d.commitment ? 'Return here if the evidence changes.' :
          d.selection?.stop ? 'Review the recommendation and commit when ready.' : 'Add evidence or a constraint to continue.');
  const failed = (d.results || []).filter(r => r.status !== 'met');
  return html`<section class="next-move"><h3>${review ? 'Needs review' : 'Next step'}</h3><p>${next}</p>
    ${review ? html`<button class="link" data-inspect="history">See what changed</button>`
      : immediate?.reason ? html`<p class="muted">${immediate.reason}</p>` : ''}
    ${!review && step?.kind === 'experiment' ? html`<button class="link" data-inspect="experiments">Review experiments</button>` : ''}
    </section>
    ${researchCard()}
    ${!d.stale && alternative ? html`<h3>Another approach</h3><p>${alternative}</p>` : ''}
    ${alternativeButton(d)}
    ${open.length ? html`<h3>Still yours to decide</h3>${bulletList(open.map(o => o.question))}` : ''}
    ${failed.length ? html`<h3>Open checks</h3>
      ${failed.map(r => html`<button class="link" data-proof="${r.id}">${r.label} · ${pretty(r.status)}</button>`)}` : ''}
    ${claimList(d)}
    ${d.claims?.length ? html`<button class="link" data-support>Advice depends on ${d.advice_claims?.length || 'all'} predictions</button>` : ''}
    <div class="row"><button class="link" data-claim>Add a prediction</button>
    <button class="link" data-links>Edit links</button></div>
    ${d.depends_on.map(id => html`<p>Depends on <button class="link" data-decision="${id}">${nameOf(id)}</button></p>`)}
    ${pendingPreviews ? html`<button data-resume>Review unsaved previews</button>` : ''}`;
}
function claimList(d) {
  if (!d.claims?.length) return '';
  return html`<h3>Predictions</h3>${d.claims.map(c => {
    const result = d.claim_results?.find(r => r.id === c.id);
    const status = d.stale && result?.status === 'supported' ? 'needs review' : result?.status || 'unresolved';
    return html`<section class="entry prediction">
      <small class="${status === 'supported' ? 'ok' : 'flag'}">${pretty(status)}</small>
      <p>${c.text}</p>
      ${c.reverse_if ? html`<p><b>Reconsider if</b> ${c.reverse_if}</p>` : ''}
      ${result?.reasons?.length ? bulletList(result.reasons) : ''}
      <details><summary>What this depends on</summary>
        ${(c.facts || []).map(id => html`<button class="link" data-fact="${id}">${factById(id)?.text || id}</button>`)}
        ${(c.checks || []).map(id => html`<button class="link" data-proof="${id}">${d.results?.find(r => r.id === id)?.label || id}</button>`)}
        ${(c.depends_on || []).map(id => html`<p>${d.claims.find(a => a.id === id)?.text || id}</p>`)}
      </details>
      <button class="link" data-outcome="${c.id}">Record outcome</button>
      <button class="link" data-claim="${c.id}">Revise prediction</button>
    </section>`;
  })}`;
}
function editClaim(id) {
  const d = state.decision;
  const claims = d.claims || [];
  const old = claims.find(c => c.id === id);
  if (id && !old) return issue('Refresh this decision to see its latest predictions.', true);
  const facts = d.sources.map(factById).filter(f => f && (!f.withdrawn || old?.facts?.includes(f.id)));
  if (!facts.length && !d.results?.length && !d.claims?.length) {
    return modal('Add a prediction', html`<p>Link evidence or add a check first so we can revisit this prediction.</p>
      <button data-fact="">Add evidence</button> <button data-check>Add a check</button>`);
  }
  form(old ? 'Revise prediction' : 'Add a prediction', html`
    <label>What do you expect to happen?<textarea name="text" rows="3" required autofocus>${old?.text}</textarea></label>
    <label>What would make you reconsider?<input name="reverse" value="${old?.reverse_if}"></label>
    <fieldset><legend>What supports this prediction?</legend>
      ${facts.map(f => checkbox('facts', f.id, f.withdrawn ? 'Withdrawn · ' + f.id : f.text, old?.facts?.includes(f.id)))}
      ${(d.results || []).map(r => checkbox('checks', r.id, r.label, old?.checks?.includes(r.id)))}
      ${claims.filter(c => c.id !== id).map(c => checkbox('depends_on', c.id, c.text, old?.depends_on?.includes(c.id)))}
    </fieldset>`, 'Save prediction', data => {
      const claim = {id: id || 'prediction-' + crypto.randomUUID(), text: data.get('text').trim(),
        reverse_if: data.get('reverse').trim(), facts: data.getAll('facts'),
        checks: data.getAll('checks'), depends_on: data.getAll('depends_on')};
      if (!claim.text || !(claim.facts.length || claim.checks.length || claim.depends_on.length))
        return issue('Describe the prediction and select at least one supporting item.');
      const revised = old ? claims.map(c => c.id === id ? claim : c) : [...claims, claim];
      edit('decide', {patch: {claims: revised}}, () => { panel = 'decision'; });
    });
}
function recordOutcome(id) {
  const claim = state.decision.claims?.find(c => c.id === id);
  if (!claim) return issue('Refresh this decision to see its latest predictions.', true);
  form('Record outcome', html`<p>${claim.text}</p>
    <label>What actually happened?<textarea name="text" rows="4" autofocus required></textarea></label>
    <label>How does it compare?<select name="verdict" required>
      <option value="">Choose an outcome</option><option value="confirmed">Confirmed</option>
      <option value="contradicted">Contradicted</option><option value="inconclusive">Inconclusive</option>
    </select></label>`, 'Save outcome', data => {
      const text = data.get('text').trim();
      if (!text) return issue('Describe what happened.');
      edit('decide', {patch: {outcome: {claim_id: id, text, verdict: data.get('verdict')}}}, () => { panel = 'history'; });
    });
}
function sourcesView(d) {
  const ordered = [...state.facts].sort((a, b) => Number(d.sources.includes(b.id)) - Number(d.sources.includes(a.id)));
  return html`<div class="row"><button data-fact="">Add evidence</button>
    ${!state.inline ? html`<button id="inspectSource" data-file>Inspect file</button>` : ''}
    <button class="link" data-check>Add a check</button><button class="link" data-bulk>Import notes in bulk</button></div>
    <p class="muted">${d.sources.length} linked to this decision. <button class="link" data-links>Edit links</button></p>
    ${ordered.map(f => {
      const peers = activeConflictsFor(f);
      return html`<div class="entry"><small class="${f.withdrawn || peers.length ? 'flag' : ''}">
        ${f.id} · ${f.withdrawn ? 'withdrawn' : pretty(f.kind)} · r${f.revision}${f.as_of ? ' · as of ' + f.as_of : ''}${d.sources.includes(f.id) ? ' · linked' : ''}
        </small><p>${f.text}</p>${quantity(f) ? html`<p><b>${quantity(f)}</b> · ${pretty(f.quality)}</p>` : ''}
        ${peers.length ? html`<p class="flag">Conflicts with ${peers.join(', ')}</p>` : ''}
        ${f.supersedes ? html`<p class="muted">Supersedes ${f.supersedes}</p>` : ''}
        ${f.quote ? html`<blockquote>${f.quote}</blockquote>` : ''}
        <small>${[f.source, f.scope].filter(Boolean).join(' · ') || 'No source recorded'}</small>
        <div class="row"><button class="link" data-fact="${f.id}">${f.withdrawn ? 'Review' : 'Correct'}</button>
        ${f.withdrawn ? '' : html`<button class="link danger" data-withdraw="${f.id}">Withdraw</button>`}</div>
      </div>`;
    })}
    ${!ordered.length ? html`<p class="muted">Add a claim, verbatim excerpt or measured value to trace what the decision uses.</p>` : ''}`;
}
function choicesView(d) {
  const reasoning = d.reasoning || {};
  return html`<h3>Why this step?</h3><p>${d.selection?.reason || 'No selection recorded yet.'}</p>
    ${alternativeButton(d)}
    ${d.next_test ? html`<h3>Next test</h3><p>${d.next_test}</p>` : ''}
    ${['alternatives', 'explanations', 'counterexamples'].map(k => reasoning[k]?.length ?
      html`<h3>${k[0].toUpperCase() + k.slice(1)}</h3>${bulletList(reasoning[k])}` : '')}
    ${(d.owners || []).map(o => html`<p class="muted">${o.question} · ${pretty(o.status)}</p>`)}
    ${(reasoning.candidates || []).map(c => html`<details>
      <summary>${pretty(c.kind)} · ${c.text}</summary><p>${c.reason}</p>
      ${c.outcomes?.length ? bulletList(c.outcomes.map(o => `${o.label} — ${o.consequence || 'Effect unknown'}`)) : ''}
      ${c.kind === 'experiment' ? html`<button class="link" data-plan="${c.id}">Plan experiment</button>` : ''}
    </details>`)}
    ${d.selection?.assessment ? html`<details><summary>Decision table</summary>${code(reasoning.table)}${code(d.selection.assessment)}</details>` : ''}
    <h3>Checks</h3>${(d.results || []).map(r => resultRow(r, d))}${menuReport(d)}${jointReport(d)}
    <button class="link" data-check>Add a check</button>`;
}
function historyView() {
  const current = state.versions?.[state.focus] || [state.decision];
  const previous = current.at(-2);
  const check = changedCheck(previous, state.decision, state.leading_check);
  return html`${pendingPreviews ? html`<button data-resume>Review unsaved previews</button>` : ''}
    <h3>${nameOf(state.focus)}</h3>
    ${[...(state.decision.outcomes || [])].reverse().map(o => html`<section class="entry prediction">
      <small>Outcome · ${pretty(o.verdict)} · r${o.revision}</small>
      <p><b>Predicted</b> · ${o.prediction}</p><p><b>Observed</b> · ${o.text}</p></section>`)}
    <dl class="changes">
      ${previous ? detail('Previous · r' + previous.revision, conclusion(previous, check)) : ''}
      ${detail('Current · r' + state.decision.revision, conclusion(state.decision, check))}
    </dl>
    ${state.undo ? html`<button class="link" data-undo>Undo revision ${state.undo.revision}</button>` : ''}
    ${[...state.changes].reverse().map(c => html`<div class="entry">
      <small>Revision ${c.revision} · ${pretty(c.kind)} · ${c.decision_id}</small>
      <p>${c.summary}</p>
      ${c.facts?.map(id => {
        const versions = state.evidence?.[id] || [];
        const old = versions.findLast(f => f.revision < c.revision);
        const changed = versions.find(f => f.revision === c.revision);
        return html`<details><summary>${id} · Source change</summary>
          ${old ? evidenceVersion(old, 'Before') : ''}
          ${changed ? evidenceVersion(changed, 'After') : ''}
          ${factById(id) ? html`<button class="link" data-fact="${id}">Review current source</button>` : ''}</details>`;
      })}
      ${c.affected?.length ? html`<details><summary>Affected decisions · ${c.affected.length}</summary>
        ${c.affected.map(id => {
          const versions = state.versions?.[id] || [];
          const old = versions.findLast(d => d.revision < c.revision);
          const changed = versions.find(d => d.revision === c.revision);
          const result = changedCheck(old, changed, changed?.primary_check);
          return html`<section class="entry">
            ${decisionById(id) ? html`<button class="link" data-decision="${id}">${nameOf(id)}</button>` : html`<p>${changed?.objective || id}</p>`}
            ${old ? html`<p><b>Before</b> · ${conclusion(old, result)}</p>` : ''}
            ${changed ? html`<p><b>After</b> · ${conclusion(changed, result)}</p>` : ''}</section>`;
        })}</details>` : ''}
    </div>`)}`;
}
// Use the same check for both columns. Prefer a flipped verdict to an
// unchanged failure on a different alternative.
function changedCheck(before, after, lead) {
  if (!before || !after) return lead;
  const old = new Map((before.results || []).map(r => [r.id, r]));
  const results = after.results || [];
  const edits = results.filter(r => {
    const prior = old.get(r.id);
    return !prior || prior.status !== r.status || prior.summary !== r.summary;
  });
  const flipped = edits.filter(r => old.has(r.id) && old.get(r.id).status !== r.status);
  const candidates = flipped.length ? flipped : edits;
  return candidates.find(r => r.id === lead)?.id || candidates[0]?.id ||
    before.results?.find(r => !results.some(next => next.id === r.id))?.id || lead;
}
function conclusion(d, check) {
  if (d.archived) return 'Archived';
  const issue = d.results?.find(r => r.status !== 'met');
  const result = d.results?.find(r => r.id === check);
  const decision = d.commitment ? `${d.status === 'needs_review' ? 'Needs review' : 'Committed'} · ${d.commitment}` : '';
  const advice = !d.stale && (d.comparison?.summary || (d.witness && jointSummary(d.witness)) ||
    ((!issue || d.active_condition != null) && d.recommendation));
  const finding = result ? `${result.label} · ${pretty(result.status)}. ${result.summary}` :
    issue?.summary || (!advice && d.results?.[0]?.summary) || (d.stale ? 'A fresh assessment is needed.' : '');
  return [decision, predictionWarning(d), advice, finding].filter(Boolean).join('\n') || 'No conclusion yet.';
}
function evidenceVersion(f, label) {
  return html`<p>${label} · r${f.revision} · ${f.withdrawn ? 'Withdrawn' : pretty(f.kind)}</p>
    <p>${f.text}${!f.withdrawn && quantity(f) ? ' · ' + quantity(f) : ''}</p>
    ${f.quote && !f.withdrawn ? html`<blockquote>${f.quote}</blockquote>` : ''}
    <small>${[f.source, f.scope].filter(Boolean).join(' · ')}</small>`;
}

// The canvas owns the topology. Native node controls share the same coordinates
// and remain keyboard accessible when the map reflows or the display scales.
function mapView(d) {
  const node = (action, label, text, attention = false) => html`<button ${action}
    class="node ${attention ? 'attention' : ''}" title="${text}"><small>${label}</small><span>${text}</span></button>`;
  const linked = (other, label) => node(html`data-decision="${other.id}"`, label, other.objective, other.stale);
  const before = [
    ...d.depends_on.map(decisionById).filter(Boolean).map(other => linked(other, 'Depends on')),
    ...d.sources.map(factById).filter(Boolean).map(f => node(html`data-fact="${f.id}"`,
      f.withdrawn ? 'Withdrawn' : quantity(f) || pretty(f.kind), f.text, f.withdrawn || f.kind === 'unresolved'))
  ];
  const after = [
    ...state.decisions.filter(other => other.depends_on.includes(d.id)).map(other => linked(other, 'Affected decision')),
    ...(d.results || []).map(r => node(html`data-proof="${r.id}"`, pretty(r.status), r.label, r.status !== 'met')),
    ...(d.reasoning?.alternatives || []).map(text => node(html`data-inspect="choices"`, 'Alternative', text)),
    ...(d.next_test ? [node(html`data-inspect="choices"`, 'Next test', d.next_test)] : [])
  ];
  const layer = items => items.length ? html`<div class="layer">${items.slice(0, showAll ? 40 : 4)}</div>` : '';
  const max = Math.max(before.length, after.length);
  return html`<div id="board" aria-label="Decision dependencies" role="group">
    <canvas aria-hidden="true"></canvas>
    ${layer(before)}
    <div class="layer"><button class="node current ${d.stale ? 'attention' : ''}" data-links>
    <small>${pretty(d.status)} · Edit links</small><span>${d.objective}</span></button></div>
    ${layer(after)}</div>
    ${max > 4 ? html`<button class="link" data-expand>${showAll ? 'Show fewer' : 'Show more links'}</button>` : ''}
    ${max > 40 && showAll ? html`<p class="muted">The map shows the first 40 links in each direction. Edit links to see all.</p>` : ''}
    <div class="row"><button class="link" data-fact="">Add evidence</button><button class="link" data-check>Add a check</button></div>
    <p class="muted">Select a source to correct it. Select the decision to change its links.</p>`;
}
function drawMap() {
  const board = $('board');
  if (!board || !board.clientWidth) return;
  const canvas = board.querySelector('canvas');
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const scale = Math.min(window.devicePixelRatio || 1, 2, 8192 / board.clientHeight);
  canvas.width = board.clientWidth * scale;
  canvas.height = board.clientHeight * scale;
  ctx.scale(scale, scale);
  const origin = board.getBoundingClientRect();
  const center = board.querySelector('.current').getBoundingClientRect();
  const x = center.left + center.width / 2 - origin.left;
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = '#729a8d';
  ctx.beginPath();
  for (const target of board.querySelectorAll('.node:not(.current)')) {
    const r = target.getBoundingClientRect();
    const top = r.top < center.top;
    const y = (top ? center.top : center.bottom) - origin.top;
    const nextY = (top ? r.bottom : r.top) - origin.top;
    const nextX = r.left + r.width / 2 - origin.left;
    ctx.moveTo(x, y);
    ctx.lineTo(x, nextY + (top ? 5 : -5));
    ctx.lineTo(nextX, nextY + (top ? 5 : -5));
    ctx.lineTo(nextX, nextY);
  }
  ctx.stroke();
}
const boardObserver = new ResizeObserver(drawMap);

// A number field is still text. Compare decimal spellings before conversion
// so JSON cannot silently round an owner's limit or underflow it to zero.
function exactField(raw) {
  const value = Number(raw);
  if (!Number.isFinite(value)) return false;
  function decimal(text) {
    const [mantissa, exponent = '0'] = text.toLowerCase().split('e');
    const [whole, fraction = ''] = mantissa.replace(/^[+-]/, '').split('.');
    const digits = (whole + fraction).replace(/^0+/, '');
    if (!digits) return '0';
    const core = digits.replace(/0+$/, '');
    const scale = Number(exponent) - fraction.length + digits.length - core.length;
    return (mantissa.startsWith('-') ? '-' : '') + core + 'e' + scale;
  }
  return decimal(raw) === decimal(String(value));
}

// Forms in the editor always operate on the snapshot that was opened.
function form(title, fields, caption, submit, extra = '') {
  modal(title, html`<form id="editForm" autocomplete="off">${fields}
    <div class="row end">${extra}<button id="save" class="primary" type="submit">${caption}</button></div>
    </form>`);
  $('editForm').onsubmit = event => {
    event.preventDefault();
    if (busy) return;
    for (const field of event.currentTarget.querySelectorAll('input[type="number"]:enabled')) {
      if (field.value && !exactField(field.value)) {
        field.focus();
        return issue('This number would lose precision. Try a different unit or fewer significant digits.');
      }
    }
    submit(new FormData(event.currentTarget), event.submitter?.value);
  };
}
const previewButton = html`<button value="preview" type="submit">Preview</button>`;
function applyPatch(action, patch, intent) {
  if (intent === 'preview') return preview([patch]);
  return edit(action, {patch});
}
function ownerEdit(key) {
  const d = state.decision;
  const commit = key === 'commitment';
  const choices = commit && state.commit_options;
  const label = commit ? 'Commit decision' : 'Save priority';
  const concerns = commit && d.results?.filter(r => r.status !== 'met');
  form(commit ? 'Your commitment' : 'Your priority', html`
    <p>${d.objective}</p>
    ${concerns?.length ? html`<p class="warning">${concerns.slice(0, 3).map(r => `${r.label} · ${pretty(r.status)}`).join(' / ')}${concerns.length > 3 ? ` and ${concerns.length - 3} more` : ''}. Review whether these checks apply to your choice.</p>` : ''}
    <label>${commit ? 'What are you committing to?' : 'What must be protected if a trade-off is necessary?'}
      ${choices ? html`<select required autofocus name="value">
        <option value="">Choose an option</option>
        ${options(choices.map(id => [id, id]), d.commitment)}
      </select>` : html`<textarea required autofocus name="value" rows="4">${d[key] || ''}</textarea>`}
    </label>
    ${choices ? html`<p class="muted">This choice will constrain future comparisons. Undo a new selection to reopen its alternatives.</p>` : ''}`, label, (data, intent) => {
      const value = data.get('value').trim();
      if (!value) return issue('Give the decision a short, specific statement.');
      applyPatch(commit ? 'commit' : 'prioritize', {[key]: value}, intent);
    }, commit ? '' : previewButton);
}
$('priority').onclick = () => ownerEdit('priority');
$('commit').onclick = () => ownerEdit('commitment');
$('undo').onclick = () => {
  const change = state.undo;
  modal('Undo the last reversible edit?', html`
    <p>This applies across the workspace, including linked decisions. The previous revision stays in the history.</p>
    ${change ? html`<p>Revision ${change.revision} · ${change.summary}</p>
      <p class="muted">${change.affected.map(nameOf).join(' · ')}</p>` : ''}
    <div class="row end"><button data-discard>Cancel</button><button class="primary" id="confirmUndo">Undo edit</button></div>`);
  $('confirmUndo').onclick = () => edit('undo', {});
};
$('focus').onclick = () => {
  modal('Decisions in this workspace', html`
    ${state.decisions.map(d => html`<button class="list-item" data-decision="${d.id}">
      <span>${d.objective}</span><small>${d.id === state.focus ? 'Current' : pretty(d.status)}</small></button>`)}
    <div class="row end"><button data-link>Link decision</button></div>`);
};
function linkedDecision() {
  const parentFacts = state.decision.sources.map(factById).filter(f => f && !f.withdrawn);
  form('Link a new decision', html`<p>The new decision depends on <b>${nameOf(state.focus)}</b>.</p>
    <label>Decision<textarea name="objective" required autofocus rows="3"></textarea></label>
    ${parentFacts.length ? html`<details><summary>Also link selected evidence</summary>
      ${parentFacts.map(f => checkbox('source', f.id, f.text))}</details>` : ''}`,
    'Create decision', data => {
      const objective = data.get('objective').trim();
      if (!objective) return issue('Give the decision a short objective.');
      const base = objective.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, 40).replace(/^-|-$/g, '') || 'decision';
      let id = base;
      for (let i = 2; decisionById(id) || state.changes.some(c => c.decision_id === id) ||
        ['constructor', 'prototype'].includes(id); i++) id = base + '-' + i;
      edit('decide', {decision_id: id, patch: {objective, depends_on: [state.focus], sources: data.getAll('source')}});
    });
}
$('linked').onclick = linkedDecision;
function checkbox(name, value, label, selected = false) {
  return html`<label class="inline"><input type="checkbox" name="${name}" value="${value}" ${selected ? 'checked' : ''}>${label}</label>`;
}
function links() {
  const d = state.decision;
  const others = state.decisions.filter(other => other.id !== d.id);
  const used = new Set((d.results || []).flatMap(r => Object.keys(r.inputs || {})));
  for (const c of d.claims || []) for (const id of c.facts || []) used.add(id);
  form('Change dependencies', html`<p>${d.objective}</p>
    <fieldset><legend>Uses these sources</legend>
      ${state.facts.map(f => used.has(f.id) ?
        html`<p>${f.withdrawn ? 'Withdrawn · ' : ''}${f.text} <small>Required by a check or prediction</small></p>` :
        checkbox('sources', f.id, (f.withdrawn ? 'Withdrawn · ' : '') + f.text, d.sources.includes(f.id)))}
      <button type="button" data-fact="" class="link">Add evidence</button>
    </fieldset>
    <fieldset><legend>Depends on these decisions</legend>
      ${others.map(other => checkbox('depends_on', other.id, other.objective, d.depends_on.includes(other.id)))}
      ${!others.length ? html`<p class="muted">No other decisions in this workspace yet.</p>` : ''}
    </fieldset>`, 'Save links', (data, intent) => {
      const selected = new Set([...used, ...data.getAll('sources')]);
      const sources = [...d.sources.filter(id => selected.has(id)), ...[...selected].filter(id => !d.sources.includes(id))];
      applyPatch('decide', {sources, depends_on: data.getAll('depends_on')}, intent);
    }, previewButton);
}
const qualities = ['unknown', 'exact', 'hard_bound', 'estimate', 'point', 'first_crossing', 'above_through', 'sample'];
const kinds = ['supplied', 'observed', 'assumption', 'unresolved', 'derived'];
function factEditor(id) {
  if (id && !factById(id)) return issue('This evidence is unavailable. Refresh the decision.', true);
  const f = factById(id) || {};
  const refs = state.decisions.filter(d => d.sources.includes(id)).map(d => brief(d.objective));
  form(id ? 'Review evidence' : 'Add evidence', html`
    ${id ? html`<p>${id} · Revision ${f.revision}${f.withdrawn ? ' · Withdrawn' : ''}</p>
      ${refs.length ? html`<p class="muted">Used by ${refs.join(' · ')}</p>` : ''}` : ''}
    <label>Claim<textarea required autofocus name="text" rows="2">${f.text}</textarea></label>
    <div class="row fields">
      ${id ? '' : html`<label>Short ID<input name="id" maxlength="64" pattern="[a-zA-Z0-9_.\\x2D]+" placeholder="e.g. capacity" required></label>`}
      <label>Kind<select name="kind">${options(kinds, f.kind)}</select></label>
      <label>Evidence class<select name="quality">${options(qualities, f.quality)}</select></label>
    </div>
    <div class="row fields">
      <label>Value or lower limit<input name="value" type="number" step="any" value="${f.value}"></label>
      <label>Upper limit<input name="upper" type="number" step="any" value="${f.upper}"></label>
      <label>Unit<input name="unit" value="${f.unit}"></label>
    </div>
    <label>Source<input name="source" value="${f.source || 'Owner'}"></label>
    <div class="row fields">
      <label>Date (YYYY-MM-DD)<input name="as_of" placeholder="2026-06-03" value="${f.as_of || ''}"></label>
      <label>Supersedes fact ID<input name="supersedes" placeholder="optional" value="${f.supersedes || ''}"></label>
    </div>
    <label>Conflicts with (comma-separated fact IDs)<input name="conflicts_with" placeholder="optional" value="${(f.conflicts_with || []).join(', ')}"></label>
    <label>Verbatim excerpt<textarea name="quote" rows="2">${f.quote}</textarea></label>
    <label>Scope<input name="scope" value="${f.scope}"></label>
    <p class="muted">Checks use supplied or observed values with a source and quote. Update the claim and excerpt together when correcting a value.</p>`,
    id ? 'Save correction' : 'Add evidence', (data, intent) => {
      const fact = Object.fromEntries(data);
      if (id) fact.id = id;
      else if (factById(fact.id)) return issue('That ID is already in use. Correct the existing source or choose a new ID.');
      if (['__proto__', 'prototype', 'constructor'].includes(fact.id)) return issue('Choose a different short ID.');
      if (!fact.text.trim()) return issue('Enter a claim.');
      for (const k of ['value', 'upper']) {
        if (fact[k] === '') delete fact[k];
        else fact[k] = Number(fact[k]);
      }
      if (!fact.as_of?.trim()) delete fact.as_of;
      else fact.as_of = fact.as_of.trim();
      if (!fact.supersedes?.trim()) delete fact.supersedes;
      else fact.supersedes = fact.supersedes.trim();
      const conflictIds = (fact.conflicts_with || '').split(',').map(s => s.trim()).filter(Boolean);
      if (conflictIds.length) fact.conflicts_with = conflictIds;
      else delete fact.conflicts_with;
      if (fact.upper != null && !(fact.value <= fact.upper)) return issue('Give a lower limit no greater than the upper limit.');
      if (fact.value != null && !fact.unit.trim()) return issue('Give this value a unit. Use 1 for a unitless number.');
      if (fact.kind === 'supplied' && fact.source === 'Owner' && !fact.quote.trim()) fact.quote = fact.text;
      if (['observed', 'supplied'].includes(fact.kind) && (!fact.quote.trim() || !fact.source.trim())) {
        return issue('Give the original source and a verbatim excerpt, or choose assumption or unresolved.');
      }
      applyPatch('correct', {facts: [fact]}, intent);
    }, html`${id && !f.withdrawn ? html`<button type="button" class="danger" data-withdraw="${id}">Withdraw</button>` : ''}${previewButton}`);
}
function withdraw(id) {
  form('Withdraw this source?', html`<blockquote>${factById(id).text}</blockquote>
    <p>Dependent decisions may need review. The record stays in history and no opposite claim is added.</p>`,
    'Withdraw source', (_, intent) => applyPatch('withdraw', {withdraw: [id]}, intent), previewButton);
}
function checkEditor() {
  const facts = state.facts.filter(f => f.value != null && !f.withdrawn);
  if (facts.length < 2) {
    modal('Add a check', html`<p>Record at least two numerical sources so the checker has a value and a limit to compare.</p>
      <div class="row end"><button data-fact="" class="primary">Add evidence</button></div>`);
    return;
  }
  const values = facts.map(f => [f.id, `${f.id} · ${brief(f.text, 46)} (${quantity(f)})`]);
  form('Check a limit', html`
    <label>Check name<input name="label" autofocus required placeholder="Can we fit the full buffer?"></label>
    <fieldset><legend>Values to add</legend>
      ${values.map(([id, text], i) => checkbox('operand', id, text, i === 0))}
    </fieldset>
    <div class="row fields">
      <label>Comparison<select name="op">${options([['le','At most'],['lt','Less than'],['ge','At least'],['gt','More than'],['eq','Equal to']])}</select></label>
      <label>Limit<select name="limit">${options(values, facts[1].id)}</select></label>
    </div>
    <p class="muted">Checks stay linked to their inputs. Missing or uncertain evidence may leave the result unresolved.</p>`,
    'Save check', (data, intent) => {
      const operands = data.getAll('operand').map(fact => ({fact}));
      const limit = data.get('limit');
      if (!operands.length || operands.some(o => o.fact === limit)) return issue('Choose at least one value and a separate limit.');
      const left = operands.length === 1 ? operands[0] : {add: operands};
      const checks = [...(state.decision.checks || [])];
      let index = checks.length + 1;
      while (checks.some(c => c.id === 'limit-' + index)) index++;
      checks.push({id: 'limit-' + index, label: data.get('label'), rule: {kind: 'compare', left, op: data.get('op'), right: {fact: limit}}});
      applyPatch('decide', {checks}, intent);
    }, previewButton);
}

// Previews never replace state. Every alternative starts at the same revision.
function menuEditor() {
  const menu = state.decision.menu;
  form('Compare design ceilings', html`
    <p>Change the limits to test. Every cost, lock and exclusion stays in force.</p>
    <label>Compare by<select name="target">${options(menu.units, menu.target)}</select></label>
    ${!menu.condition ? html`<label>Goal<select name="goal">${options([
      ['least','Lowest use or smallest increase'],
      ['most','Highest use within all limits']
    ], menu.maximize_within_limit ? 'most' : 'least')}</select></label>` : ''}
    <div class="row fields">${menu.units.map((unit,i) => html`<label>${unit}
      <input name="cap" type="number" min="0" max="9007199254740991" required value="${menu.caps[i]}"></label>`)}</div>
    ${menu.locked.length ? html`<p class="muted">Locked choices · ${menu.locked.join(', ')}</p>` : ''}
    <details><summary>Costs and exclusions</summary>${code({groups: menu.groups, fixed: menu.fixed, banned: menu.banned})}</details>`,
    'Preview ceilings', data => {
      const caps = data.getAll('cap').map(Number);
      const next = {...menu, target: data.get('target'), caps};
      if (data.get('goal') === 'most') next.maximize_within_limit = true;
      else delete next.maximize_within_limit;
      preview([{menu: next}]);
    });
}
function jointEditor() {
  const req = state.decision.joint || {resolution: 1, claim: 'robust', locks: {}};
  const borders = state.limits || state.resource_borders || [];
  const targets = borders.map(b => {
    const cap = b.hard_limit ? b.ceiling : (b.stretch_ceiling ?? b.ceiling);
    return [b.id, `${b.label || b.id} · ${cap} ${b.unit}${b.provisional ? ' (provisional)' : ''}`];
  });
  if (req.border_id && !targets.some(([id]) => id === req.border_id)) targets.push([req.border_id, req.border_id]);
  form('Find a joint limit', html`
    <p>Test one ceiling with every other limit and commitment held fixed. Adopting a repair changes that ceiling in the workspace.</p>
    ${state.decision.menu ? html`<p class="warning">Adoption replaces this decision’s menu comparison with a joint check of the workspace graph.</p>` : ''}
    <label>Limit<select name="border_id" required>${options(targets, req.border_id)}</select></label>
    <div class="row fields">
      <label>Step size<input type="number" min="0" step="any" name="resolution" value="${req.resolution}" required></label>
      <label>Claim<select name="claim">${options([['robust','Robust · upper bounds'], ['optimistic','Optimistic · lower bounds']], req.claim)}</select></label>
    </div>
    ${Object.keys(req.locks).length ? html`<p class="muted">Existing locks</p>${code(req.locks)}` : ''}
    <label>Additional locks, one dimension=choice per line<textarea name="locks" rows="2" placeholder="chip=fast"></textarea></label>`,
    'Preview joint limit', data => {
      const resolution = Number(data.get('resolution'));
      if (!(resolution > 0)) return issue('Choose a positive step size.');
      const locks = new Map(Object.entries(req.locks));
      for (const entry of lines(data.get('locks'))) {
        const [group, option, ...extra] = entry.split('=').map(x => x.trim());
        if (!group || !option || extra.length || locks.has(group)) return issue('Use one new dimension=choice per line and keep existing locks.');
        locks.set(group, option);
      }
      preview([{joint: {border_id: data.get('border_id'), claim: data.get('claim'), resolution, locks: Object.fromEntries(locks)}}]);
    });
}
function alternativeButton(d) {
  const available = d.reasoning?.alternatives?.length || d.selection?.action?.outcomes?.length ||
    d.menu || d.witness || d.results?.length;
  return available ? html`<button type="button" class="link" data-alternatives>${d.menu ? 'Compare designs and costs' : 'Compare alternatives'}</button>` : '';
}
function compareAlternatives() {
  const d = state.decision;
  const alternatives = d.reasoning?.alternatives || [];
  const outcomes = d.selection?.action?.outcomes || [];
  const checks = d.results || [];
  modal('Compare alternatives', html`
    ${alternatives.length ? html`<div class="comparison">
      <section><h3>Current conclusion</h3><p>${conclusion(d)}</p></section>
      ${alternatives.map((text, i) => html`<section><h3>Alternative ${i+1}</h3><p>${text}</p></section>`)}
    </div>` : ''}
    ${outcomes.length ? html`<h3>${d.selection.action.text}</h3>
      <div class="comparison">${outcomes.map(o => html`<section><h3>${o.label}</h3><p>${o.consequence || 'Effect unknown'}</p></section>`)}</div>` : ''}
    ${checks.length ? html`<h3>Requirements</h3><div class="comparison">
      ${checks.map(r => html`<section><h3>${r.label}</h3><p class="${r.status === 'met' ? 'ok' : 'flag'}">${pretty(r.status)}</p>
        <p>${r.summary}</p>
        ${r.detail && Object.keys(r.detail).length ? html`<dl>${Object.entries(r.detail).map(([k,v]) => detail(pretty(k), String(v)))}</dl>` : ''}
        ${r.limitations?.length ? bulletList(r.limitations) : ''}</section>`)}
    </div>` : ''}
    ${menuReport(d, true)}${jointReport(d)}
    ${d.menu ? html`<h3>Costs by design choice</h3>
      <p class="muted">Individual costs exclude fixed amounts and other stages. See the verified totals above for the complete design.</p>
      ${d.menu.groups.map((group, index) => html`<table>
        <thead><tr><th scope="col">Stage ${index+1}</th>${d.menu.units.map(u => html`<th scope="col">${u}</th>`)}</tr></thead>
        <tbody>${Object.entries(group).map(([label, costs]) => html`<tr>
          <th scope="row">${label}${d.menu.locked.includes(label) ? ' · locked' : ''}</th>${costs.map(x => html`<td>${x}</td>`)}
        </tr>`)}</tbody></table>`)}
      <button class="link" data-menu>Try different ceilings</button>` : ''}
    ${d.next_test ? html`<h3>What to test next</h3><p>${d.next_test}</p>` : ''}
    <div class="row end"><button id="varyChanges">Compare changes</button><button data-discard>Done</button></div>`, true);
  for (const result of editor.querySelectorAll('.result')) result.open = true;
  $('varyChanges').onclick = compareEditor;
}
function compareEditor() {
  const numerical = state.facts.filter(f => state.decision.sources.includes(f.id) &&
    !f.withdrawn && f.value != null && f.upper == null &&
    ['supplied', 'observed'].includes(f.kind) && !['above_through', 'first_crossing'].includes(f.quality));
  const targets = [...numerical.map(f => [f.id, `${f.id} · ${quantity(f)}`]), ['', 'Owner priority']];
  form('Compare changes', html`<p>Try one or two alternatives against revision ${state.revision}. Only the change you adopt will be saved.</p>
    ${alternativeButton(state.decision)}
    ${pendingPreviews ? html`<button type="button" class="link" data-resume>Review unsaved previews</button>` : ''}
    ${state.decision.menu ? html`<button type="button" class="link" data-menu>Compare design ceilings</button>` : ''}
    ${state.decision.joint || state.limits?.length || state.resource_borders?.length ?
      html`<button type="button" class="link" data-joint>Find a joint limit</button>` : ''}
    <label>Vary<select id="vary" name="vary">${options(targets)}</select></label>
    <p id="baseline" class="muted"></p>
    <label>Option A<input name="a" required autofocus></label>
    <label>Option B (optional)<input name="b"></label>
    <p class="muted">For a withdrawal, interval or new excerpt, use Preview in the source editor.</p>`,
    'Preview changes', data => {
      const f = factById(data.get('vary'));
      const values = [data.get('a').trim(), data.get('b').trim()].filter(Boolean);
      if (!values.length) return issue('Enter at least one proposed change.');
      preview(values.map(value => {
        if (!f) return {priority: value};
        // Preserve the units and class, never falsely attribute a new value to an old quote.
        const text = `${f.id} = ${value} ${f.unit}`;
        return {facts: [{id: f.id, kind: 'supplied', quality: f.quality, scope: f.scope, value: Number(value),
          unit: f.unit, text, source: 'Owner proposal', quote: value}]};
      }));
    });
  $('vary').onchange = () => {
    const f = factById($('vary').value);
    $('baseline').textContent = f ?
      `${f.text} · Enter ${f.unit || 'values'} as ${pretty(f.quality)}. Adoption records your supplied value with a new source.` :
      `Current priority · ${state.decision.priority || 'No priority recorded'}`;
    for (const el of $('editForm').querySelectorAll('input')) {
      el.type = f ? 'number' : 'text';
      el.step = 'any';
      el.value = '';
    }
  };
  $('vary').onchange();
}
$('compare').onclick = () => state.decision.menu ? menuEditor() : compareEditor();
function projection(snapshot, index, changed, before) {
  const d = snapshot.decision;
  const change = snapshot.changes?.at(-1);
  const impacted = change?.affected || [];
  const patch = snapshot.preview?.patch;
  const advice = !d.stale && !d.comparison && !d.witness && d.recommendation &&
    (d.active_condition != null || !d.results?.length);
  const impactedOthers = impacted.filter(id => id !== d.id);
  return html`<section class="trial"><h3>${patch ? 'Option ' + (index === 0 ? 'A' : 'B') : 'Current decision'}</h3>
    <small>${pretty(d.status)}${d.stale && d.status !== 'needs_review' ? ' · review needed' : ''}</small>
    ${advice ? html`<p class="verdict">${d.recommendation}</p>` : ''}
    ${d.witness && !before ? html`<p class="verdict">${jointSummary(d.witness)}</p>` : ''}
    ${changed.length ? html`<dl>${changed.map(id => {
      const f = snapshot.facts.find(item => item.id === id);
      const value = !f ? 'absent' : f.withdrawn ? 'withdrawn' : quantity(f) || f.text;
      return detail(id, value);
    })}</dl>` : ''}
    ${d.priority && (!patch || d.priority !== state.decision.priority) ? html`<p><b>Priority</b> · ${d.priority}</p>` : ''}
    ${(d.results || []).map(r => html`<details class="trialCheck"><summary class="${r.status === 'met' ? 'ok' : 'flag'}">
      ${r.label} · ${pretty(r.status)}</summary><p>${r.summary}</p></details>`)}
    ${d.menu && d.comparison ? html`<p><b>Limits</b> · ${d.menu.units.map((u,i) => d.menu.caps[i] + ' ' + u).join(' · ')}</p>
      <p>${d.stale ? 'Earlier comparison · ' : ''}${d.comparison.summary}</p>` : ''}
    ${menuReport(d)}${jointReport(before ? {...d, witness: before} : d)}
    <details><summary>Full response</summary><p class="prose">${snapshot.answer}</p></details>
    ${patch && snapshot.impact ? impactLine(snapshot.impact) : ''}
    ${patch && impactedOthers.length ? html`<p><b>Also affected</b></p>${bulletList(impactedOthers.map(nameOf))}` : ''}
    ${patch ? html`<details><summary>Proposed edits</summary>${code(patch)}</details>
      ${before ? html`<p>${jointSummary(before)}</p><p class="warning">Adopting changes ${before.border_id} from ${before.original_ceiling} to ${before.passing_ceiling}.</p>` : ''}
      <button class="primary" data-adopt="${index}">Adopt ${index === 0 ? 'A' : 'B'}</button>` : ''}
    </section>`;
}
function preview(patches) {
  run('Checking alternatives…', async () => {
    const trials = [];
    const boundaries = [];
    for (const patch of patches) {
      // Projection installs the repaired ceiling in a scratch workspace. Keep
      // the original passing and failing boundary from the read-only check.
      if (patch.joint) {
        const {result} = await post({action: 'compare', ...context(), revision: state.revision, joint: patch.joint});
        if (result.status !== 'repaired') {
          return modal('Joint result', html`<p>${jointSummary(result)}</p>
            ${jointReport({joint: patch.joint, witness: result})}
            <div class="row end"><button data-joint>Change inputs</button><button data-discard>Close</button></div>`);
        }
        boundaries.push(result);
      } else boundaries.push(null);
      const result = await post({action: 'preview', ...context(), decision_id: state.focus, revision: state.revision,
        intent: state.decision.intent || $('intent').value, patch});
      if (!result.preview || result.preview.base_revision !== state.revision) {
        return issue('The preview does not match this revision. Refresh the decision to compare again.', !state.inline);
      }
      trials.push(result);
    }
    offerPreviews(trials, boundaries);
  });
}
function offerPreviews(trials, boundaries = [], draft) {
  if (!state) return issue('Open a decision before trying a hypothetical change.');
  if (trials.some(t => !t.preview || t.preview.base_revision !== state.revision ||
    t.preview.decision_id !== state.focus || (t.preview.workspace_id && t.preview.workspace_id !== state.workspace_id))) {
    return issue('The preview does not match this decision. Refresh to compare again.', !state.inline);
  }
  if (draft && pendingPreviews?.collecting) {
    trials = [pendingPreviews.trials[0], ...trials];
    boundaries = [pendingPreviews.boundaries[0], ...boundaries];
  }
  clearRecovery();
  pendingPreviews = {trials, boundaries, draft};
  inspect(panel);
  resumePreviews();
}
function resumePreviews() {
  if (!pendingPreviews) return;
  const {trials, boundaries, draft} = pendingPreviews;
  const changed = new Set();
  for (const {preview: {patch}} of trials) {
    patch.facts?.forEach(f => changed.add(f.id));
    patch.withdraw?.forEach(id => changed.add(id));
  }
  modal('Compare with revision ' + state.revision, html`
    <p>The current decision stays in effect until you adopt a change. Open a check to see the calculation.</p>
    <div class="comparison">${projection(state, null, [...changed])}
      ${trials.map((trial, i) => projection(trial, i, [...changed], boundaries[i]))}</div>
    <div class="row end">
      ${draft && trials.length === 1 ? html`<button id="anotherPreview">Try another what-if</button>` : ''}
      <button data-discard id="discardPreviews">Discard previews</button>
    </div>`, true);
  if ($('anotherPreview')) $('anotherPreview').onclick = () => {
    pendingPreviews.collecting = true;
    if ($('reply').value === draft) $('reply').value = '';
    editor.close();
    $('reply').focus();
  };
  $('discardPreviews').onclick = () => {
    pendingPreviews = null;
    inspect(panel);
  };
  for (const btn of editor.querySelectorAll('[data-adopt]')) {
    btn.onclick = () => edit('adopt', {preview: trials[Number(btn.dataset.adopt)].preview}, () => {
      if (draft && draft === $('reply').value) $('reply').value = '';
    });
  }
}
function compile() {
  modal('Export decision', html`<form id="exportForm">
    <div class="row fields">
      <label>Format<select id="target" name="target">${options([
        ['short','Short memo'],
        ['explanation','Full explanation'],
        ['spec','System specification (Markdown)'],
        ['slides','Slide storyboard (Markdown)'],
        ['checklist','Execution checklist (Markdown)'],
        ['decision-note','Decision note (Markdown)'],
        ['agent','Agent bundle (JSON)'],
        ['portable','Portable workspace (JSON)'],
      ])}</select></label>
      <label id="wordLimit">Maximum words<input name="max_words" type="number" min="1" max="10000" step="1" value="220"></label>
      <button class="primary" id="generate">Generate</button>
    </div><p class="muted" id="portableHint" hidden>Includes every decision, previous revisions and quoted evidence. Review before sharing. Use Import workspace to open a private copy.</p></form><div id="document"></div>`);
  const noWordLimit = new Set(['agent', 'portable', 'spec', 'slides', 'checklist', 'decision-note']);
  const limits = {short: '220', explanation: ''};
  let format = $('target').value;
  const words = $('wordLimit').querySelector('input');
  words.placeholder = 'No limit';
  $('exportForm').oninput = $('exportForm').onchange = () => {
    limits[format] = words.value;
    format = $('target').value;
    words.value = limits[format] || '';
    $('portableHint').hidden = format !== 'portable';
    $('wordLimit').hidden = noWordLimit.has(format);
    words.disabled = $('wordLimit').hidden;
    $('document').replaceChildren();
  };
  $('exportForm').onsubmit = event => {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const target = data.get('target');
    const structured = ['agent', 'portable'].includes(target);
    const markdownFmt = ['spec', 'slides', 'checklist', 'decision-note'].includes(target);
    const fields = !noWordLimit.has(target) && data.get('max_words') ? {max_words: Number(data.get('max_words'))} : {};
    run('Preparing handoff…', async () => {
      const result = await post({action: 'compile', ...context(), decision_id: state.focus, revision: state.revision, target, ...fields});
      if (result.revision !== state.revision) return issue('The decision changed. Refresh before exporting.', !state.inline);
      const text = typeof result.document === 'string'
        ? result.document
        : (typeof result.document?.markdown === 'string' ? result.document.markdown : JSON.stringify(result.document, null, 2));
      if (download) URL.revokeObjectURL(download);
      const ext = structured ? 'json' : (markdownFmt ? 'md' : 'txt');
      const mime = structured ? 'application/json' : 'text/plain;charset=utf-8';
      download = URL.createObjectURL(new Blob([text], {type: mime}));
      const file = `decision-${state.focus}-r${state.revision}-${target}.${ext}`;
      $('document').innerHTML = html`<pre id="output" tabindex="0">${text}</pre>
        <div class="row end"><small>Revision ${state.revision}</small>
          <button id="copy">Copy</button><a class="download" download="${file}" href="${download}">Download</a></div>`;
      $('copy').onclick = async () => {
        try {
          await navigator.clipboard.writeText(text);
          $('copy').textContent = 'Copied';
        } catch {
          window.getSelection().selectAllChildren($('output'));
          issue('Copy the selected text using your device’s copy command.');
        }
      };
    });
  };
}
$('compile').onclick = compile;

// Explicit project access. Reading an excerpt never adds it to the decision.
const policy = () => state.experiments?.settings || {};
const jobs = () => state.experiments?.jobs || [];
const lines = value => value.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
function supportForm() {
  const d = state.decision;
  form('Which predictions must hold?', html`<p>Select the predictions this advice depends on. Their prerequisites count too. Leave all unchecked to require every prediction.</p>
    ${d.claims.map(c => checkbox('requiredClaim', c.id, c.text, d.advice_claims?.includes(c.id)))}
    <p class="muted">Unclassified evidence still matters. Changes to this scope may require a new review. Complete branch tables and comparisons always use all evidence.</p>`, 'Update dependencies', data => {
      edit('decide', {patch: {advice_claims: data.getAll('requiredClaim')}}, () => { panel = 'decision'; });
    });
}
function researchCard() {
  const gap = state.investigation;
  if (!gap) {
    if (!state.stop) return '';
    return html`<section class="entry"><h3>Research settled</h3>
      <p class="ok">${state.stop_reason || 'All advice-supporting evidence is settled; further research cannot change the choice.'}</p></section>`;
  }
  return html`<section class="entry"><h3>What could change the decision?</h3>
    <p>${gap.question}</p><p class="muted">${gap.rationale}${gap.downstream_impact ? ` Affects ${gap.downstream_impact} downstream decision${gap.downstream_impact === 1 ? '' : 's'}.` : ''}</p>
    ${gap.outcomes.map(o => html`<p><b>${pretty(o.label)}</b> · ${o.consequence}</p>`)}
    ${!state.inline && policy().root ? html`<button data-search>Find project evidence</button>`
      : html`<button class="link" data-inspect="sources">Review evidence</button>`}</section>`;
}
function openAudit() {
  run('Auditing workspace…', async () => {
    const report = await post({action: 'audit', ...context()});
    const c = report.counts || {};
    modal('Workspace audit', html`
      <table><thead><tr><th scope="col">Metric</th><th scope="col">Count</th></tr></thead>
      <tbody>
        <tr><th scope="row">Decisions / Dependencies</th><td>${c.decisions} / ${c.dependencies}</td></tr>
        <tr><th scope="row">Committed / Needs review / Stale</th><td>${c.committed} / ${c.needs_review} / ${c.stale}</td></tr>
        <tr><th scope="row">Facts / Withdrawn / Active contradictions</th><td>${c.facts} / ${c.withdrawn} / ${c.active_contradictions}</td></tr>
        <tr><th scope="row">Stale experiments</th><td>${c.stale_experiments}</td></tr>
      </tbody></table>
      ${report.contradictions?.length ? html`<h3>Active contradictions</h3>${report.contradictions.map(item => html`<section class="entry">
        <p class="flag"><b>${item.fact_a}</b> (${item.source_a || 'unknown'}${item.as_of_a ? ', ' + item.as_of_a : ''}) vs <b>${item.fact_b}</b> (${item.source_b || 'unknown'}${item.as_of_b ? ', ' + item.as_of_b : ''})</p>
        ${item.affected_decisions?.length ? html`<p class="muted">Affects: ${item.affected_decisions.map(id => html`<button class="link" data-decision="${id}">${id}</button> `)}</p>` : ''}
      </section>`)}` : ''}
      ${report.needs_review?.length ? html`<h3>Commitments needing review</h3>${report.needs_review.map(item => html`<section class="entry">
        <button class="link" data-decision="${item.id}">${item.id} · ${brief(item.objective, 90)}</button>
        <p class="muted">Earlier commitment: ${item.commitment}</p>
      </section>`)}` : ''}
      ${report.most_depended?.length ? html`<h3>Highest-leverage decisions</h3>${report.most_depended.map(item => html`<p>
        <button class="link" data-decision="${item.id}">${item.id}</button> · ${item.downstream_count} downstream · ${brief(item.objective, 70)}
      </p>`)}` : ''}
      <div class="row end"><button data-discard>Close</button></div>`, true);
  });
}
$('audit').onclick = openAudit;
function openDiagnose() {
  run('Running cross-domain diagnostics…', async () => {
    const res = await post({action: 'diagnose', ...context()});
    const d = res.diagnostics || {};
    const borders = d.resource_borders || [];
    const relax = d.preferred_relaxation || [];
    const cycles = (d.dsm?.clusters || []).filter(c => c.size > 1);
    const waits = d.temporal?.wait_rules || [];
    const bundle = res.agent_bundle_summary || {};
    modal('Cross-domain workspace diagnostics', html`
      <p class="${res.feasible ? 'ok' : 'flag'}"><b>${res.feasible ? 'Feasible across all active limits and dependencies' : 'Conflict detected across active limits or rules'}</b> · ${bundle.module_tasks || 0} module tasks · ${bundle.research_spikes || 0} open spikes</p>
      ${borders.length ? html`<h3>Resource borders</h3><table><thead><tr><th scope="col">Limit</th><th scope="col">Booked / Ceiling</th><th scope="col">Slack</th><th scope="col">State</th></tr></thead><tbody>
        ${borders.map(b => html`<tr><th scope="row">${b.label}</th><td>${b.total_draw} / ${b.ceiling} ${b.unit}</td><td>${b.slack >= 0 ? '+' + b.slack : b.slack} ${b.unit}</td><td>${pretty(b.state)}</td></tr>`)}
      </tbody></table>` : html`<p class="muted">No numeric resource borders projected yet.</p>`}
      ${relax.length ? html`<h3>Smallest conflict relaxation</h3>${relax.map(m => html`<section class="entry"><p class="flag"><b>${pretty(m.domain)}</b> · ${m.label}</p></section>`)}` : ''}
      ${cycles.length ? html`<h3>Cyclic dependency clusters</h3>${cycles.map(c => html`<section class="entry"><p class="flag">Cycle across: ${c.members.join(' ↔ ')}</p></section>`)}` : ''}
      ${waits.length ? html`<h3>Schedule wait gates</h3>${waits.map(w => html`<section class="entry"><p><b>${w.event}</b> · ${w.description}</p></section>`)}` : ''}
      <div class="row end"><button data-discard>Close</button></div>`, true);
  });
}
if ($('diagnose')) $('diagnose').onclick = openDiagnose;
function searchSources() {
  form('Find project evidence', html`<p>${state.investigation.question}</p>
    <label>Project files, one relative path per line<textarea name="files" required rows="4" autofocus></textarea></label>
    <p class="muted">Search is local in ${policy().root}. Review each match before saving evidence.</p>`, 'Find passages', data => {
    const files = data.get('files').split(/\r?\n/).map(f => f.trim()).filter(Boolean);
    if (!files.length) return issue('Choose at least one file.');
    const snapshot = state;
    run('Finding passages…', async () => {
      const result = await post({action:'investigate', ...context(), decision_id:state.focus, revision:state.revision, files});
      if (state !== snapshot || state.revision !== result.revision) return issue('Refresh the decision before continuing.', true);
      modal('Project passages', html`<p>${result.scope}</p>
        ${result.matches.length ? result.matches.map((hit, i) => html`<section class="entry">
          <b>${hit.file} · line ${hit.first}</b><blockquote>${hit.quote}</blockquote>
          <button data-passage="${i}">Inspect passage</button></section>`) : html`<p>No matching lines found.</p>`}
        <button data-search>Search again</button>`);
      for (const button of $('content').querySelectorAll('[data-passage]')) {
        button.onclick = () => inspectSource(result.matches[Number(button.dataset.passage)]);
      }
    });
  });
}
function inspectSource(range = {}) {
  if (!policy().root) return settings(true);
  form('Inspect a project file', html`<p>Read lines in <b>${policy().root}</b>.</p>
    <label>Relative filename<input name="file" required autofocus placeholder="docs/requirements.md" value="${range.file}"></label>
    <div class="row fields">
      <label>First line<input type="number" name="first" min="1" value="${range.first || 1}" required></label>
      <label>Last line<input type="number" name="last" min="1" value="${range.last || 1}" required></label>
    </div><p class="muted">The excerpt stays out of the decision until you add it.</p>`, 'Read excerpt', data => {
      const inspect = {file: data.get('file').trim(), first: Number(data.get('first')), last: Number(data.get('last'))};
      if (!inspect.file || inspect.last < inspect.first || inspect.first < 1) return issue('Choose a relative filename and a valid line range.');
      run('Reading excerpt…', async () => {
        const source = await post({action: 'inspect', ...context(), revision: state.revision, inspect});
        if (range.digest && inspect.file === range.file && source.digest !== range.digest)
          return issue('The file changed after search. Search again before using this passage.');
        if (source.revision != null && source.revision !== state.revision) return issue('The workspace changed. Refresh before inspecting again.', true);
        let number = 1;
        while (factById('file-' + number)) number++;
        form('Review file excerpt', html`<p>${source.source}</p>
          <blockquote>${source.quote}</blockquote><p class="muted">${source.scope}</p>
          ${source.digest && !source.source.includes(source.digest) ? html`<small>${source.digest}</small>` : ''}
          <label>What does this show?<textarea name="text" rows="3" required>${source.quote}</textarea></label>
          <p class="muted">Adding this excerpt links it to the decision. Future provider requests can include it.</p>`,
          'Add evidence', values => {
            const text = values.get('text').trim();
            if (!text) return issue('Describe what the excerpt shows.');
            const fact = {id: 'file-' + number, kind: 'observed', text, quality: 'unknown',
              source: source.source, quote: source.quote, scope: source.scope};
            edit('correct', {patch: {facts: [fact]}}, () => { panel = 'sources'; });
          }, html`<button type="button" id="changeRange">Change lines</button>`);
        $('changeRange').onclick = () => inspectSource(inspect);
      });
    });
}
function settings(readNext = false) {
  if (state.inline) return modal('Workspace settings', html`<p>Start a saved workspace to inspect project files and run local experiments.</p>`);
  const s = policy(), c = s.container || {};
  form('Workspace settings', html`
    <h3>Project access</h3>
    <label>Absolute project directory<input name="root" value="${s.root}" ${readNext ? 'autofocus required' : ''}></label>
    <p class="muted">Choose a directory to inspect specific files, even when experiments are off. Clear it to remove access.</p>
    <h3>Experiments</h3>
    ${checkbox('enabled', 'yes', 'Enable local experiments for this workspace', s.enabled)}
    ${checkbox('require_approval', 'yes', 'Require my approval before each run', s.require_approval)}
    <p class="muted">When enabled, your provider can propose numerical experiments. With approval off, eligible proposals run immediately.</p>
    ${jobs().some(j => ['running', 'pending', 'succeeded'].includes(j.status))
      ? html`<p class="warning">Changing these settings, including the project directory, marks pending, running and successful experiments as stale.</p>` : ''}
    <details ${c.enabled ? 'open' : ''}><summary>Docker limits and files</summary>
      ${checkbox('docker', 'yes', 'Allow trusted local Linux images', c.enabled)}
      <p class="warning">A container can read selected files and image contents. Choose a dedicated project without secrets. Keep credentials out of arguments and logs.</p>
      <label>Approved local image IDs, one per line<textarea name="images" rows="2" placeholder="sha256: followed by 64 lowercase hex digits">${c.allowed_images?.join('\n')}</textarea></label>
      <div class="row fields">
        <label>CPUs<input type="number" name="cpus" min="1" max="8" required value="${c.cpus ?? 2}"></label>
        <label>Memory (MiB)<input type="number" name="memory" min="64" max="8192" required value="${c.memory_mib ?? 2048}"></label>
        <label>Timeout (s)<input type="number" name="timeout" min="1" max="600" required value="${c.timeout_secs ?? 120}"></label>
      </div>
    </details>`, 'Save settings', data => {
      const root = data.get('root').trim();
      const container = {enabled: data.has('docker'), allowed_images: lines(data.get('images')),
        cpus: Number(data.get('cpus')), memory_mib: Number(data.get('memory')), timeout_secs: Number(data.get('timeout'))};
      if (container.enabled && (!root || !container.allowed_images.length || container.allowed_images.some(image => !/^sha256:[0-9a-f]{64}$/.test(image)))) {
        return issue('Choose a project directory and approve at least one full local sha256 image ID in Docker settings.');
      }
      const settings = {enabled: data.has('enabled'), require_approval: data.has('require_approval'), container};
      if (root) settings.root = root;
      const current = state;
      edit('settings', {settings}, () => { panel = readNext || (!settings.enabled && root) ? 'sources' : 'experiments'; })
        .then(() => { if (readNext && state !== current && policy().root) inspectSource(); });
    });
}
$('settings').onclick = () => settings();
function specFields(kind) {
  if (kind === 'container') return html`
    <label>Local image<select name="image">${options(policy().container.allowed_images)}</select></label>
    <label>Absolute executable path, then one argument per line
      <textarea name="argv" required rows="3" placeholder="/usr/bin/python3&#10;/workspace/test.py"></textarea></label>
    <label>Project files to copy, one relative path per line<textarea name="files" rows="2"></textarea></label>
    <p class="warning">Review the files and command. Keep sensitive files, credentials and private data out of the container.</p>`;
  if (kind === 'queue') return html`
    <p class="muted">Each tick adds arrivals, serves work, then drops waiting items over capacity. The queue starts empty and carries over between cycles.</p>
    <label>Arrivals per tick, comma separated<input name="arrivals" required placeholder="420, 420, 120, 120"></label>
    <div class="row fields">
      <label>Service per tick<input type="number" min="0" name="service_per_tick" required></label>
      <label>Capacity<input type="number" min="0" name="capacity" required></label>
      <label>Cycles<input type="number" min="1" max="100000" name="repeats" value="1" required></label>
    </div>`;
  const simulation = kind === 'simulation';
  return html`<label>Postfix expression<input name="expression" maxlength="1024" required placeholder="${simulation ? 'rand rand + 1.5 >' : 'x 2 * 12 +'}"></label>
    <p class="muted">Write the operands first. For example, <code>x 2 *</code> doubles x. ${simulation ? 'Use rand for a uniform draw.' : ''}</p>
    <div class="row fields">
      ${simulation ? html`<label>Seed<input name="seed" type="number" min="0" required value="42"></label>
        <label>Trials<input name="trials" type="number" min="1" max="100000" required value="1000"></label>` :
        html`<label>Start<input name="start" type="number" step="any" required value="1"></label>
        <label>Step<input name="step" type="number" step="any" min="0" required value="1"></label>
        <label>Count<input name="count" type="number" min="1" max="${kind === 'sweep' ? 1024 : 100000}" required value="4"></label>`}
    </div>
    ${kind === 'threshold' ? html`<div class="row fields">
      <label>Comparison<select name="comparison">${options([['at_least','At least'], ['at_most','At most']])}</select></label>
      <label>Threshold<input type="number" name="target" required step="any"></label>
    </div>` : ''}`;
}
function experimentInput(kind, data) {
  const spec = kind === 'container' ? {image: data.get('image'), argv: lines(data.get('argv')), files: lines(data.get('files'))} : {kind};
  for (const key of ['seed','trials','start','step','count','target','capacity','service_per_tick','repeats']) {
    if (data.has(key)) spec[key] = Number(data.get(key));
  }
  for (const key of ['comparison','expression']) if (data.has(key)) spec[key] = data.get(key);
  if (kind === 'queue') {
    const entries = data.get('arrivals').split(',').map(s => s.trim());
    if (entries.some(v => !/^\d+$/.test(v))) return issue('Use whole numbers, separated by commas, for arrivals.');
    spec.arrivals = entries.map(Number);
    if (spec.arrivals.length > 1024 || spec.arrivals.length * spec.repeats > 100000 ||
      !spec.arrivals.every(Number.isSafeInteger) || ![spec.capacity, spec.service_per_tick].every(Number.isSafeInteger)) {
      return issue('Use up to 1,024 arrivals and 100,000 total ticks. Counts must be safe whole numbers.');
    }
  }
  if (spec.step != null && spec.step <= 0) return issue('The step must be greater than zero.');
  if (kind === 'simulation' && !Number.isSafeInteger(spec.seed)) return issue('Use a seed from 0 to 9,007,199,254,740,991.');
  return {backend: kind === 'container' ? 'container' : 'numerical', spec};
}
function followUpFields() {
  const kind = $('method').value;
  const methods = kind === 'threshold' ? ['found','first_x','first_y','failing_x','failing_y','evaluated']
    : kind === 'queue' ? ['dropped','arrivals','served','peak_backlog','peak_required','peak_tick','final_backlog','final_required','first_overflow_tick','first_drained_tick']
    : ['mean','min','max','count'];
  const fields = $('nextInputs');
  if (!$('scheduleFollowUp').checked || kind === 'container') return fields.replaceChildren();
  fields.innerHTML = html`<fieldset><legend>Follow-up condition</legend>
    <div class="row fields"><label>Metric<select name="metric">${options(methods)}</select></label>
    <label>Comparison<select name="testOp">${options([['at_least','At least'],['at_most','At most']])}</select></label>
    <label>Threshold<input name="testValue" type="number" step="any" required></label></div>
    <label>Follow-up question<input name="nextPurpose" required maxlength="2048"></label>
    <p class="muted">Repeat this method with the inputs below and the same outcomes, assumptions and cost per run.
      ${policy().require_approval ? 'A matching follow-up needs its own approval.' : 'A matching follow-up runs automatically.'}</p>
    <div id="followSpec">${specFields(kind)}</div>
  </fieldset>`;
  for (const el of $('followSpec').querySelectorAll('[name]')) {
    el.value = $('spec').querySelector(`[name="${el.name}"]`).value;
    el.name = 'next_' + el.name;
  }
}
function experiment(candidate) {
  const s = policy();
  const methods = [['sweep','Parameter sweep'], ['threshold','Threshold search'], ['simulation','Seeded simulation'], ['queue','Queue replay']];
  if (s.container?.enabled) methods.push(['container','Docker container']);
  const facts = state.facts.filter(f => !f.withdrawn);
  form('New experiment', html`
    <label>What would this settle?<input name="purpose" required autofocus maxlength="2048" value="${candidate?.text}"></label>
    <label>Expected cost<input name="cost" required maxlength="512" placeholder="One local run, at most one second"></label>
    <fieldset><legend>How would the decision change?</legend>
    ${[1, 2].map(i => html`<div class="row fields">
      <label>Outcome ${i}<input name="label${i}" maxlength="512" required></label>
      <label>Effect ${i}<input name="effect${i}" maxlength="2048" required></label>
    </div>`)}
    </fieldset>
    ${facts.length ? html`<details><summary>Link assumptions</summary>${facts.map(f => checkbox('fact', f.id, f.text))}</details>` : ''}
    <label>Method<select name="method" id="method">${options(methods)}</select></label>
    <div id="spec">${specFields('sweep')}</div>
    <label class="inline" id="followChoice"><input type="checkbox" id="scheduleFollowUp">Plan one conditional follow-up</label>
    <div id="nextInputs"></div>
    <p class="muted">${s.require_approval ? 'You can inspect the proposal before approval.' : 'This job will run on submission.'}</p>`,
    s.require_approval ? 'Submit for approval' : 'Run experiment', data => {
      const kind = data.get('method');
      const outcomes = [1, 2].map(i => ({label: data.get('label' + i).trim(), effect: data.get('effect' + i).trim()}));
      if (outcomes[0].label.toLowerCase() === outcomes[1].label.toLowerCase() || outcomes[0].effect === outcomes[1].effect) {
        return issue('Give each outcome a different label and effect.');
      }
      const input = experimentInput(kind, data);
      if (!input) return;
      const experiment = {purpose: data.get('purpose'), expected_cost: data.get('cost'), fact_refs: data.getAll('fact'), outcomes, input};
      if (data.has('metric')) {
        const next = new FormData();
        for (const [key, value] of data) if (key.startsWith('next_')) next.append(key.slice(5), value);
        const repeated = experimentInput(kind, next);
        if (!repeated) return;
        experiment.follow_up = {metric: data.get('metric'), comparison: data.get('testOp'), threshold: Number(data.get('testValue')),
          proposal: {...experiment, input: repeated, purpose: data.get('nextPurpose')}};
      }
      edit('experiment', {experiment}, () => { panel = 'experiments'; }, 'Submitting experiment…');
    });
  if (candidate?.outcomes?.length === 2) {
    candidate.outcomes.forEach((o,i) => {
      $('editForm').elements.namedItem('label' + (i+1)).value = o.label;
      $('editForm').elements.namedItem('effect' + (i+1)).value = o.consequence || '';
    });
  }
  $('scheduleFollowUp').onchange = followUpFields;
  $('method').onchange = () => {
    $('spec').innerHTML = specFields($('method').value);
    $('followChoice').hidden = $('method').value === 'container';
    $('scheduleFollowUp').checked = false;
    followUpFields();
  };
}
function modelResults({kind, steps, metrics, points}) {
  const xName = kind === 'queue' ? 'Tick' : kind === 'simulation' ? 'Trial' : 'Input';
  const yName = kind === 'queue' ? 'Backlog' : 'Result';
  const retained = points.length;
  const table = (x, y, rows) => html`<table><thead><tr><th scope="col">${x}</th><th scope="col">${y}</th></tr></thead>
    <tbody>${rows.map(([name, value]) => html`<tr><th scope="row">${name}</th><td>${value}</td></tr>`)}</tbody></table>`;
  return html`<p class="muted">${pretty(kind)} · ${steps} steps. Results apply to this model.</p>
    ${table('Metric', 'Value', Object.entries(metrics).map(([k,v]) => [pretty(k), v]))}
    ${retained ? html`<details><summary>Trace · ${retained} retained points</summary>
      <div class="trace" tabindex="0">${table(xName, yName, points.map(p => [p.x, p.y]))}</div>
      </details>` : ''}`;
}
function jobsView() {
  const s = policy();
  return html`<div class="row"><h3>Experiments</h3>${s.enabled && !state.inline ? html`<button data-experiment>New experiment</button>` : ''}</div>
    ${state.decision.reasoning?.candidates?.filter(c => c.kind === 'experiment').map(c =>
      html`<p>${c.text}</p><p class="muted">${c.reason}</p>${s.enabled ? html`<button class="link" data-plan="${c.id}">Plan experiment</button>` : ''}`)}
    <p class="muted">${state.inline ? 'Experiments need a saved workspace.' : !s.enabled ? 'Experiments are off. Enable them in Settings.' :
      s.require_approval ? 'New proposals wait for your approval.' : 'New proposals run immediately.'}</p>
    ${state.experiments?.archived?.length ? html`<details><summary>Imported experiments · ${state.experiments.archived.length} unverified</summary>
      <p>Historical reports only. Check the original inputs before relying on these results.</p>
      ${state.experiments.archived.map(report => html`<details><summary>${report.purpose} · ${pretty(report.reported_status)}</summary>${code(report)}</details>`)}
    </details>` : ''}
    ${[...jobs()].reverse().map(job => {
      const output = job.result || job.late_result;
      const model = output?.backend === 'numerical' ? output.value : null;
      const external = ['failed', 'timed_out', 'stale'].includes(job.status);
      return html`<section class="entry"><small>${pretty(job.status)} · r${job.revision} · ${job.proposal.expected_cost}</small>
        <h3>${job.proposal.purpose}</h3>
        ${job.decision_id && job.decision_id !== state.focus ? html`<button class="link" data-decision="${job.decision_id}">${nameOf(job.decision_id)}</button>` : ''}
        ${job.reason ? html`<p class="flag">${job.reason}</p>` : ''}
        ${job.limitations ? html`<p class="muted">${job.limitations}</p>` : ''}
        ${job.parent_id ? html`<p class="muted">Follow-up to ${jobs().find(j => j.id === job.parent_id)?.proposal.purpose || 'an earlier experiment'}</p>` : ''}
        ${job.follow_up_note ? html`<p class="muted">${job.follow_up_note}</p>` : ''}
        ${job.late_result ? html`<p class="flag">The inputs changed before this result arrived. It is kept for historical review.</p>` : ''}
        ${model && job.status === 'succeeded' ? modelResults(model) : ''}
        ${model && job.status !== 'succeeded' ? html`<details><summary>Earlier results, no longer current</summary>${modelResults(model)}</details>` : ''}
        <details><summary>Inputs and outcomes</summary>${code(job.proposal)}</details>
        ${output?.backend === 'container' ? html`<p>Exit code ${output.value.exit_code} · ${output.value.elapsed_ms} ms.
          ${output.value.truncated ? 'Logs truncated.' : ''} Inspect retained logs locally via the CLI.</p>` : ''}
        ${job.observations?.map(({observation, revision}) => html`<details><summary>External observation · r${revision} · unverified</summary>
          <p>${observation.text}</p><blockquote>${observation.quote}</blockquote>
          <small>${observation.source} · ${observation.scope}</small></details>`)}
        <div class="row">
          ${external ? html`<button data-spec="${job.id}">Experiment plan</button>
            ${(job.observations?.length || 0) < 4 ? html`<button data-import-result="${job.id}">Import result</button>` : ''}` : ''}
          ${job.status === 'pending' ? html`<button data-review="${job.id}">Review proposal</button>` : ''}
          ${['pending', 'running'].includes(job.status) ? html`<button class="danger" data-cancel="${job.id}">Cancel job</button>` : ''}
        </div>
      </section>`;
    })}`;
}
function experimentPlan(id) {
  const job = jobs().find(j => j.id === id);
  const plan = {decision_id: job.decision_id, job_id: job.id, snapshot_id: job.snapshot_id, proposal: job.proposal};
  download = URL.createObjectURL(new Blob([JSON.stringify(plan, null, 2)], {type: 'application/json'}));
  modal('Experiment plan', html`<p>This is the proposed test. No result has been verified.</p>
    ${code(plan)}<div class="row end"><a class="download" href="${download}" download="experiment-plan-r${job.revision}.json">Download plan</a></div>`);
}
function importResult(id) {
  const job = jobs().find(j => j.id === id);
  form('Import an external result', html`<p>${job.proposal.purpose}</p>
    <p class="muted">This observation stays separate from verified results. It does not change the decision.</p>
    <label>Observation<input name="text" maxlength="2048" required autofocus></label>
    <label>Verbatim excerpt<textarea name="quote" required rows="3" maxlength="4096"></textarea></label>
    <label>Source<input name="source" maxlength="1024" required placeholder="Test log or report"></label>
    <label>Scope and limitations<input name="scope" maxlength="1024" required></label>
    <p class="muted">Omit credentials and unrelated log entries.</p>`, 'Import result', data => {
      const observation = Object.fromEntries(data);
      if (Object.values(observation).some(v => !v.trim())) return issue('Complete the observation, source, excerpt and scope.');
      edit('import_result', {job_id: id, decision_id: job.decision_id || state.focus, observation}, () => { panel = 'experiments'; });
    });
}
function review(id) {
  const job = jobs().find(job => job.id === id);
  const docker = job.proposal.input.backend === 'container';
  modal('Review before running', html`<p>${job.proposal.purpose}</p>
    ${docker ? html`<p class="warning">Approval runs the selected local image with the listed files. Check the command and file list before approving.</p>
      ${code({root: policy().root, limits: policy().container})}` : ''}
    <p>${job.limitations}</p>
    ${code(job.proposal)}
    <p class="muted">Input snapshot · ${job.snapshot_id}</p>
    <div class="row end"><button data-cancel="${id}">Cancel job</button>
      <button class="primary" id="approve">Approve and run</button></div>`);
  $('approve').onclick = () => edit('approve', {job_id: id}, null, 'Starting experiment…');
}
$('experiments').onclick = () => inspect('experiments', true);
function scheduleJobs() {
  clearTimeout(refreshJob);
  if (!state || state.inline || busy || editor.open || !jobs().some(j => j.status === 'running')) return;
  refreshJob = setTimeout(async () => {
    const snapshot = state;
    try {
      const latest = await fetchDecision();
      if (!busy && !editor.open && state === snapshot && latest.revision > snapshot.revision) show(latest);
    } catch {
      if (state === snapshot && !busy && !editor.open) {
        issue('Could not refresh experiments. Use Refresh to retry.');
        return;
      }
    }
    scheduleJobs();
  }, 1800);
}

// An approval or immediate run can hold its HTTP request open. The store gives
// each submitted job the SHA-256 of its operation ID. Only cancel that job.
async function launchJob(payload) {
  let finished = false, timer, cancellation;
  const request = post(payload, true);
  const operationId = payload.operation_id;
  editor.scrollTop = 0;
  const check = async () => {
    try {
      let id = payload.job_id;
      if (!id) {
        const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(operationId));
        id = 'sha256:' + Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, '0')).join('');
      }
      const snapshot = await fetchDecision();
      if (finished || cancellation) return;
      const job = snapshot.experiments?.jobs.find(j => j.status === 'running' && (j.id === id || j.parent_id === id));
      if (job) {
        if ($('stopJob')?.dataset.job !== job.id) {
          $('working').innerHTML = html`${job.parent_id ? 'Running follow-up…' : 'Running experiment…'}
            <button id="stopJob" data-job="${job.id}" class="danger">Cancel job</button>`;
        }
        $('stopJob').onclick = () => {
          $('working').textContent = 'Cancelling…';
          cancellation = post({action: 'cancel', workspace_id: snapshot.workspace_id, decision_id: snapshot.focus,
            revision: snapshot.revision, job_id: job.id, operation_id: crypto.randomUUID()}).catch(() => {
              cancellation = null;
              if (!finished) {
                $('working').textContent = 'Checking job status…';
                timer = setTimeout(check, 500);
              }
            });
        };
      } else if ($('stopJob')) $('working').textContent = 'Checking the result…';
    } catch {
      if (!finished) $('working').textContent = 'Waiting for experiment status…';
    }
    if (!finished && !cancellation) timer = setTimeout(check, 1500);
  };
  timer = setTimeout(check, 450);
  try {
    const response = await request;
    const stopped = await cancellation;
    return stopped?.revision > response.revision ? stopped : response;
  } catch (error) {
    const stopped = await cancellation;
    if (stopped) return stopped;
    throw error;
  } finally {
    finished = true;
    clearTimeout(timer);
  }
}
function refresh() {
  // A refresh is a read. Keep a copy of an unsaved form for manual review,
  // without applying stale field values to newly fetched facts.
  const old = $('editForm');
  const draft = old && !old.elements.namedItem('argv') && !old.elements.namedItem('root')
    ? [...new FormData(old)].map(([key, value]) => `${pretty(key)} · ${value}`).join('\n') : '';
  const revision = state.revision;
  run('Refreshing…', async () => {
    show(await fetchDecision());
    if (draft) modal('Review your unsaved draft', html`<p>The workspace is now at revision ${state.revision}. Review the latest values before editing again.</p>
      <label>Draft from revision ${revision}<textarea readonly rows="8">${draft}</textarea></label>
      <div class="row end"><button data-discard>Back to decision</button></div>`);
  });
}
$('refresh').onclick = refresh;
document.addEventListener('click', event => {
  const button = event.target.closest('button');
  if (!button || busy || button.disabled) return;
  const data = button.dataset;
  if ('open' in data) run('Opening decision…', async () => show(await post({action: 'get', workspace_id: data.open})));
  else if ('list' in data) recent();
  else if ('bulk' in data) bulkImport();
  else if ('file' in data) inspectSource();
  else if ('search' in data) searchSources();
  else if ('support' in data) supportForm();
  else if ('resume' in data) resumePreviews();
  else if ('undo' in data) $('undo').click();
  else if ('reply' in data) {
    const box = $('reply');
    box.value += (box.value.trim() ? '\n' : '') + data.reply;
    box.focus();
  }
  else if ('panel' in data) inspect(data.panel, true);
  else if ('inspect' in data) inspect(data.inspect, true);
  else if ('decision' in data) run('Opening decision…', async () => show(await fetchDecision(data.decision)));
  else if ('refresh' in data) refresh();
  else if ('link' in data) linkedDecision();
  else if ('links' in data) links();
  else if ('fact' in data) factEditor(data.fact);
  else if ('withdraw' in data) withdraw(data.withdraw);
  else if ('claim' in data) editClaim(data.claim);
  else if ('outcome' in data) recordOutcome(data.outcome);
  else if ('check' in data) checkEditor();
  else if ('menu' in data) menuEditor();
  else if ('joint' in data) jointEditor();
  else if ('alternatives' in data) compareAlternatives();
  else if ('proof' in data) {
    inspect('choices', true);
    const index = state.decision.results?.findIndex(r => r.id === data.proof);
    const row = $('panel').querySelectorAll('.result')[index];
    if (!row) return issue('This check is unavailable. Refresh the decision.', true);
    row.open = true;
    row.querySelector('summary').focus();
  } else if ('expand' in data) {
    showAll = !showAll;
    inspect('map');
  } else if ('experiment' in data) experiment();
  else if ('plan' in data) {
    if (policy().enabled && !state.inline) experiment(state.decision.reasoning.candidates.find(c => c.id === data.plan));
    else inspect('experiments', true);
  }
  else if ('spec' in data) experimentPlan(data.spec);
  else if ('importResult' in data) importResult(data.importResult);
  else if ('review' in data) review(data.review);
  else if ('cancel' in data) edit('cancel', {job_id: data.cancel}, null, 'Cancelling…');
  else if ('discard' in data) editor.close();
});
updateHint();
const route = new URLSearchParams(location.search);
if (route.get('workspace')) {
  $('start').hidden = true;
  run('Opening decision…', async () => {
    const query = {action: 'get', workspace_id: route.get('workspace')};
    if (route.get('decision')) query.decision_id = route.get('decision');
    show(await post(query));
    if (route.get('fact') && state.decision.sources.includes(route.get('fact'))) factEditor(route.get('fact'));
  }).then(() => {
    if (state) return;
    $('start').hidden = false;
    updateAddress();
    recent();
  });
} else {
  recoverDraft();
  recent();
}
