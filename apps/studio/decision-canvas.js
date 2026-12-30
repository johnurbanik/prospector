// Loaded only on the private Studio map. The classic spatial editor supplies
// movement, zoom, selection, notes, links, and snapshots. Every persisted edit
// goes through the same revision guard as the decision view.
'use strict';
mapView = (() => {
  const params = new URLSearchParams(location.search);
  const workspace_id = params.get('workspace');
  let focus = params.get('decision');
  let decisions = new Map();
  let sources = new Map();
  let queued = false;
  let writing = null;
  let pending = null;
  let problem = null;
  let changingGoal = false;

  const current = n => n.source_ref === 'decision:' + focus;
  const goal = () => graph.board_nodes.find(current);
  const address = (decision = focus, fact) => {
    const query = new URLSearchParams({workspace: workspace_id, decision});
    if (fact) query.set('fact', fact);
    return '/?' + query;
  };
  const board = () => ({nodes: graph.board_nodes, edges: graph.board_edges});
  const unsaved = () => !!(queued || pending || changingGoal || gesture?.n && gesture.moved);

  function card(n) {
    if (!n.source_ref) return {label: statusLabel(n)};
    const [type, id] = n.source_ref.split(':');
    if (type === 'evidence') {
      const f = sources.get(id);
      return {label: f?.withdrawn ? 'Withdrawn' : 'Evidence', action: 'Source'};
    }
    const status = decisions.get(id)?.status;
    const label = current(n) ? 'Decision' : 'Linked decision';
    return {
      focus: current(n),
      label: status === 'needs_review' ? label + ' · review' : label,
      action: current(n) ? 'Edit goal' : 'Open'
    };
  }

  function actions(items) {
    const n = items[0];
    const manual = items.some(item => !item.source_ref);
    const link = items.length === 2 && manual ? btn('connect', 'Connect') : '';
    const change = items.length > 1 ? btn('merge', 'Combine as note')
      : btn('edit', card(n).action || 'Edit', 'primary');
    const set = items.every(item => !item.source_ref)
      ? btn('pick', 'Highlight') + btn('park', 'Set aside') + btn('drop', 'Rule out') + btn('restore', 'Reopen')
      : '';
    return link + change + set + btn('clear', 'Clear', 'clear');
  }

  function renderMap() {
    $('goal').textContent = goal().text;
    $('caption').textContent = 'Drag to arrange. Select two cards to connect a note. Open a source to correct it.';
    $('undo').disabled = !undoStack.length;
    $('hint').hidden = true;
    drawBoard();
  }

  // Read through the same endpoint on first open and after semantic undo.
  // Keep server IDs intact. An incomplete response must never become a fresh
  // board on the next save.
  async function request(body) {
    const res = await api('/api/decision', 'POST', {workspace_id, decision_id: focus || undefined, ...body});
    const value = res.data;
    if (!res.ok) {
      const issue = new Error(value?.error || 'Studio could not save this change.');
      issue.conflict = res.status === 409 && value?.code !== 'busy';
      issue.invalid = res.status === 400;
      throw issue;
    }
    if (value?.workspace_id !== workspace_id || !Number.isSafeInteger(value.revision)) {
      throw new Error('Studio returned an incomplete workspace.');
    }
    if (body.revision != null && value.revision !== body.revision + 1) {
      throw Object.assign(new Error('The workspace changed again.'), {conflict: true});
    }
    return value;
  }

  function adopt(value) {
    const g = value.graph;
    const nodes = g?.board_nodes;
    const edges = g?.board_edges || [];
    if (!value.focus || (focus && focus !== value.focus) || !Array.isArray(nodes) ||
        new Set(nodes.map(n => n.id)).size !== nodes.length ||
        !nodes.some(n => n.source_ref === 'decision:' + value.focus) ||
        nodes.some(n => !isValidId(n.id) || !Object.hasOwn(types, n.kind) || !Object.hasOwn(states, n.state) ||
          !Number.isFinite(n.x) || !Number.isFinite(n.y)) ||
        !Array.isArray(edges) || edges.some(e => !Object.hasOwn(rel, e.kind))) {
      throw new Error('Studio did not return the selected map.');
    }
    decisions = new Map(value.decisions.map(d => [d.id, d]));
    sources = new Map(value.facts.map(f => [f.id, f]));
    focus = value.focus;
    revision = value.revision;
    graph = {...g, board_edges: edges};
    renderMap();
    setStatus('Saved · rev ' + revision);
  }

  // Keep the exact request for a transport retry. A stale response never
  // rolls forward a draft or substitutes a newer revision on its behalf.
  function recover(error) {
    problem = error;
    setStatus('Map unsaved');
    const message = error.conflict
      ? 'Another client changed this decision. Your draft stays here. Save a copy before reloading.'
      : 'Your draft stays in this tab. ' + error.message;
    const box = $('freshBanner');
    box.innerHTML = '<span id="mapMessage"></span><div class="actions">' +
      (error.conflict ? '' : '<button id="mapRetry">Retry save</button>') +
      '<button id="mapCopy">Download draft</button>' +
      '<button id="mapCompare">View saved decision</button>' +
      '<button id="mapReload">Reload saved map</button></div>';
    $('mapMessage').textContent = message;
    box.hidden = false;
    if ($('mapRetry')) $('mapRetry').onclick = () => {
      problem = null;
      box.hidden = true;
      drain();
    };
    $('mapCopy').onclick = () => {
      const draft = {workspace_id, decision_id: focus, base_revision: revision, board: board()};
      saveDownload('map-draft.json', JSON.stringify(draft, null, 2), 'application/json');
    };
    $('mapCompare').onclick = () => window.open(address(), '_blank', 'noopener');
    $('mapReload').onclick = () => {
      dialog('Discard this draft?', '<p>Reloading replaces your unsaved edits with the latest saved map.</p>' +
        '<button id="mapDiscard" class="warn">Discard and reload</button>');
      $('mapDiscard').onclick = () => {
        window.removeEventListener('beforeunload', warn);
        location.reload();
      };
    };
  }

  function warn(e) {
    if (unsaved() || $('dialog').open && $('dialogbody').querySelector('textarea')) {
      e.preventDefault();
      e.returnValue = true;
    }
  }

  function lockGoal(on) {
    changingGoal = on;
    for (const el of [$('plane'), $('heading'), document.querySelector('.tools')]) el.inert = on;
  }

  async function flush() {
    while (pending || queued) {
      if (!pending) {
        queued = false;
        pending = {action: 'board', operation_id: uuid(), revision, board: clone(board())};
      }
      setStatus('Saving…');
      const result = await request(pending);
      if (pending.action === 'undo') {
        // Reverting only the old goal text would leave dependents stale.
        // The shared undo operation restores the actual decision history.
        const saved = await request({action: 'canvas'});
        if (saved.revision !== result.revision) undoStack.length = 0;
        else undoStack.pop();
        adopt(saved);
      } else if (changingGoal) {
        adopt(result);
      } else {
        // A later drag or note edit may already exist. A layout receipt
        // advances the revision only, leaving those edits in place.
        revision = result.revision;
      }
      pending = null;
      lockGoal(false);
    }
    setStatus('Saved · rev ' + revision);
    return true;
  }

  function drain() {
    if (problem) return Promise.resolve(false);
    if (!writing) {
      writing = flush().catch(error => {
        recover(error);
        return false;
      }).finally(() => { writing = null; });
    }
    return writing;
  }

  function save() {
    queued = true;
    if (problem?.invalid && !changingGoal) {
      // A rejected board can be repaired and resubmitted as a new edit.
      pending = problem = null;
      $('freshBanner').hidden = true;
    }
    return drain();
  }

  async function follow(url) {
    if (changingGoal || gesture || !await drain() || unsaved()) return;
    location.assign(url);
  }

  function edit(n) {
    const [type, id] = n.source_ref.split(':');
    if (type === 'evidence') return follow(address(focus, id));
    if (!current(n)) return follow(address(id));
    dialog('Edit decision goal',
      '<form id="mapGoal"><p>Changing the goal can put earlier commitments and linked decisions up for review.</p>' +
      '<label for="what">Goal</label><textarea id="what" rows="4" required></textarea>' +
      '<div class="actions"><button class="primary">Update goal</button></div></form>');
    const field = $('what');
    field.value = n.text;
    field.oninput = () => field.setCustomValidity('');
    $('mapGoal').onsubmit = async e => {
      e.preventDefault();
      const text = field.value.trim();
      if (text === n.text) return closeBox();
      if (!text || new TextEncoder().encode(text).length > 16384) {
        field.setCustomValidity('Use a goal of 1 to 16384 bytes.');
        return field.reportValidity();
      }
      if (changingGoal || !await drain() || unsaved() || !$('dialog').open || $('what') !== field) return;
      lockGoal(true);
      remember();
      undoStack.at(-1).objective = true;
      n.text = text;
      closeBox();
      commit();
    };
  }

  async function undo() {
    if (!undoStack.length || gesture || changingGoal) return;
    if (undoStack.at(-1).objective) {
      if (!await drain() || unsaved()) return;
      lockGoal(true);
      pending = {action: 'undo', operation_id: uuid(), revision};
      return drain();
    }
    const previous = undoStack.pop();
    graph = previous.graph;
    messages = previous.messages;
    sel = [];
    commit();
    fit();
  }

  function guide() {
    dialog('Use the decision map',
      '<p>Drag a card to move it. Drag the paper to pan. Zoom with the controls or use Fit to see the whole map.</p>' +
      '<p>Add an idea or double-click open space. Select two cards to connect a note. Highlighting a note keeps it visible for discussion.</p>' +
      '<p>Notes and their links are for brainstorming. Open the decision to commit, change dependencies or review a source. The green outline marks your current goal.</p>');
  }

  async function open() {
    try {
      if (!/^[0-9a-f]{32}$/.test(workspace_id) || shareToken()) throw new Error('Invalid workspace.');
      const value = await request({action: 'canvas'});
      states.lead = 'Highlighted';
      types.fact = 'Reference note';
      $('space').classList.add('wide');
      $('space').hidden = false;
      $('rename').textContent = 'Edit goal';
      $('rename').onclick = () => edit(goal());
      $('undo').onclick = undo;
      $('help').hidden = false;
      $('help').onclick = guide;
      $('finish').textContent = 'Back to decision';
      $('finish').hidden = false;
      $('finish').onclick = $('home').onclick = () => follow(address());
      $('home').setAttribute('aria-label', 'Back to decision');
      adopt(value);
      fit();
      window.addEventListener('beforeunload', warn);
      window.addEventListener('pageshow', e => {
        if (e.persisted && !unsaved() && !$('dialog').open) location.reload();
      });
    } catch (error) {
      $('space').hidden = true;
      $('finish').hidden = true;
      $('home').onclick = () => location.assign('/');
      $('help').textContent = 'Reload';
      $('help').hidden = false;
      $('help').onclick = () => location.reload();
      setStatus('Could not open this decision. Return to decisions or reload.');
    }
  }

  return {open, card, actions, edit, save, render: renderMap};
})();
