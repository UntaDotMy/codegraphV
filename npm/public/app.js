const statusEl = document.querySelector('#status');
const projectEl = document.querySelector('#project');
const messageEl = document.querySelector('#message');
const resultsEl = document.querySelector('#results');
const formEl = document.querySelector('#search-form');
const searchEl = document.querySelector('#search');

/** @param value: value to render as text; */
function text(value) {
  return value === null || value === undefined ? '' : String(value);
}

/** @param path: API path; @param body: JSON request body, when posting; */
async function api(path, body) {
  const response = await fetch(path, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'content-type': 'application/json', 'x-codegraphv-viewer': '1' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || `request failed (${response.status})`);
  return data;
}

/** @param status: index status object from the API; */
function renderStatus(status) {
  statusEl.replaceChildren();
  const entries = status && typeof status === 'object' ? Object.entries(status).slice(0, 8) : [['State', status]];
  for (const [key, value] of entries) {
    const cell = document.createElement('div');
    const term = document.createElement('dt');
    const detail = document.createElement('dd');
    term.textContent = key;
    detail.textContent = typeof value === 'object' ? JSON.stringify(value) : text(value);
    cell.append(term, detail);
    statusEl.append(cell);
  }
}

/** @param item: one result record from the index; */
function rowTitle(item) {
  if (!item || typeof item !== 'object') return text(item);
  return text(item.name || item.symbol || item.title || item.file || item.path || JSON.stringify(item));
}

/** @param item: one result record from the index; */
function rowMeta(item) {
  if (!item || typeof item !== 'object') return '';
  const parts = [item.kind, item.file || item.path, item.line ? `line ${item.line}` : '', item.language];
  return parts.filter(Boolean).map(text).join('  ·  ');
}

/** @param results: result value returned by the API; @param heading: label for this result set; */
function renderResults(results, heading) {
  resultsEl.replaceChildren();
  const list = Array.isArray(results) ? results : results && Array.isArray(results.results) ? results.results : null;
  messageEl.textContent = list ? `${heading}: ${list.length} result${list.length === 1 ? '' : 's'}` : heading;
  if (!list) {
    const pre = document.createElement('pre');
    pre.textContent = JSON.stringify(results, null, 2);
    resultsEl.append(pre);
    return;
  }
  if (list.length === 0) {
    const empty = document.createElement('p');
    empty.textContent = 'No matches in the index. Check the spelling, or re-run codegraphV sync.';
    resultsEl.append(empty);
    return;
  }
  for (const item of list.slice(0, 50)) {
    const row = document.createElement('article');
    row.className = 'row';
    const main = document.createElement('div');
    const title = document.createElement('h3');
    const meta = document.createElement('p');
    title.textContent = rowTitle(item);
    meta.className = 'meta';
    meta.textContent = rowMeta(item);
    main.append(title, meta);
    const actions = document.createElement('div');
    actions.className = 'actions';
    for (const kind of ['callers', 'callees', 'impact']) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'secondary';
      button.textContent = kind[0].toUpperCase() + kind.slice(1);
      button.addEventListener('click', async () => {
        messageEl.textContent = `Loading ${kind}…`;
        try {
          const data = await api('/api/relation', { kind, symbol: rowTitle(item) });
          renderResults(data.results, `${kind} of ${rowTitle(item)}`);
        } catch (error) {
          messageEl.textContent = error.message;
        }
      });
      actions.append(button);
    }
    row.append(main, actions);
    resultsEl.append(row);
  }
}

/** @param event: form submit event; */
async function onSearch(event) {
  event.preventDefault();
  const search = searchEl.value.trim();
  if (!search) return;
  messageEl.textContent = 'Searching the index…';
  try {
    const data = await api('/api/query', { search, limit: 20 });
    renderResults(data.results, `Symbols matching ${search}`);
  } catch (error) {
    messageEl.textContent = error.message;
  }
}

formEl.addEventListener('submit', onSearch);

/** @param data: status payload from the API; */
function onStatus(data) {
  projectEl.textContent = data.projectPath;
  renderStatus(data.status);
  const initial = new URLSearchParams(location.search).get('q');
  /** @param initial: initial search text from the URL; */
  if (initial) {
    searchEl.value = initial;
    formEl.requestSubmit();
  }
}

/** @param error: status request failure; */
function onStatusError(error) {
  projectEl.textContent = 'Status unavailable';
  messageEl.textContent = error.message;
}

api('/api/status').then(onStatus).catch(onStatusError);
