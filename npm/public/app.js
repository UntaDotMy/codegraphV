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

/** @param value: candidate record; */
function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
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

/** @param bytes: byte count from native status; */
function formatBytes(bytes) {
  if (!Number.isFinite(bytes)) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/** @param counts: native count map such as nodesByKind; */
function topCounts(counts) {
  if (!isRecord(counts)) return '';
  /** @param a: first count entry; @param b: second count entry; */
  function byCountDesc(a, b) {
    return b[1] - a[1];
  }
  /** @param entry: one count entry; */
  function formatEntry(entry) {
    return `${entry[0]} ${entry[1]}`;
  }
  return Object.entries(counts).sort(byCountDesc).slice(0, 3).map(formatEntry).join(' · ');
}

/** @param status: native status object from the API; */
function renderStatus(status) {
  statusEl.replaceChildren();
  const index = isRecord(status) && isRecord(status.index) ? status.index : {};
  const updated = Number.isFinite(status?.lastUpdated)
    ? new Date(status.lastUpdated).toLocaleString('en-GB')
    : '';
  const entries = [
    ['State', index.state ?? (status?.initialized ? 'initialized' : 'not initialized')],
    ['Files', status?.fileCount],
    ['Symbols', status?.nodeCount],
    ['Edges', status?.edgeCount],
    ['Version', status?.version],
    ['Database', formatBytes(status?.dbSizeBytes)],
    ['Languages', isRecord(status?.filesByLanguage) ? Object.keys(status.filesByLanguage).join(' · ') : ''],
    ['Top kinds', topCounts(status?.nodesByKind)],
    ['Pending refs', index.pendingRefs],
    ['Updated', updated],
  ];
  /** @param entry: one status entry; */
  function hasValue(entry) {
    return entry[1] !== '' && entry[1] !== undefined && entry[1] !== null;
  }
  const shownEntries = entries.filter(hasValue);
  for (const [key, value] of shownEntries) {
    const cell = document.createElement('div');
    const term = document.createElement('dt');
    const detail = document.createElement('dd');
    term.textContent = key;
    detail.textContent = text(value);
    cell.append(term, detail);
    statusEl.append(cell);
  }
}

/** @param item: native query item, relation entry or affected entry; */
function normalizeRow(item) {
  if (!isRecord(item)) return { name: text(item), meta: '' };
  const node = isRecord(item.node) ? item.node : item;
  const name = text(node.name || node.qualifiedName || node.filePath || '');
  const place = node.filePath
    ? `${node.filePath}${node.startLine ? `:${node.startLine}` : ''}`
    : '';
  const lines = Array.isArray(item.lines) && item.lines.length > 0
    ? `lines ${item.lines.join(', ')}`
    : '';
  const relations = Array.isArray(item.relationships) ? item.relationships.join(' · ') : '';
  const score = Number.isFinite(item.score) ? `score ${item.score.toFixed(1)}` : '';
  const parts = [node.kind, place, node.language, relations, lines, score];
  return {
    name,
    file: text(node.filePath),
    meta: parts.filter(Boolean).map(text).join('  ·  '),
  };
}

/** @param data: native result value; @param kind: query, callers, callees or impact; */
function resultList(data, kind) {
  if (Array.isArray(data)) return data;
  if (!isRecord(data)) return null;
  /** @param kind: impact carries the affected list; */
  if (kind === 'impact') return Array.isArray(data.affected) ? data.affected : null;
  /** @param kind: relation list key; */
  if (kind === 'callers' || kind === 'callees') {
    return Array.isArray(data[kind]) ? data[kind] : null;
  }
  return null;
}

/** @param data: native result value; @param heading: label for this result set; @param kind: result kind; */
function renderResults(data, heading, kind) {
  resultsEl.replaceChildren();
  const list = resultList(data, kind);
  if (!list) {
    messageEl.textContent = heading;
    const pre = document.createElement('pre');
    pre.textContent = JSON.stringify(data, null, 2);
    resultsEl.append(pre);
    return;
  }
  const total = isRecord(data) && Number.isFinite(data.total) ? data.total : list.length;
  const shown = Math.min(list.length, 50);
  messageEl.textContent = total > shown
    ? `${heading}: showing ${shown} of ${total}`
    : `${heading}: ${list.length} result${list.length === 1 ? '' : 's'}`;
  if (list.length === 0) {
    const empty = document.createElement('p');
    empty.textContent = 'No matches in the index. Check the spelling, or re-run codegraphV sync.';
    resultsEl.append(empty);
    return;
  }
  for (const item of list.slice(0, 50)) {
    const row = normalizeRow(item);
    const article = document.createElement('article');
    article.className = 'row';
    const main = document.createElement('div');
    const title = document.createElement('h3');
    const meta = document.createElement('p');
    title.textContent = row.name;
    meta.className = 'meta';
    meta.textContent = row.meta;
    main.append(title, meta);
    const actions = document.createElement('div');
    actions.className = 'actions';
    for (const relationKind of ['callers', 'callees', 'impact']) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'secondary';
      button.textContent = relationKind[0].toUpperCase() + relationKind.slice(1);
      button.addEventListener('click', async () => {
        messageEl.textContent = `Loading ${relationKind} of ${row.name}…`;
        try {
          const body = { kind: relationKind, symbol: row.name };
          if (row.file) body.file = row.file;
          const reply = await api('/api/relation', body);
          renderResults(reply.results, `${relationKind} of ${row.name}`, relationKind);
        } catch (error) {
          messageEl.textContent = error.message;
        }
      });
      actions.append(button);
    }
    article.append(main, actions);
    resultsEl.append(article);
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
    renderResults(data.results, `Symbols matching ${search}`, 'query');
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
