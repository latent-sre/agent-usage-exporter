'use strict'
const $ = id => document.getElementById(id)
const root = document.documentElement
const live = root.dataset.mode === 'live'
const views = live ? ['Activity', 'Subscriptions', 'System'] : ['Overview', 'Usage', 'Workloads', 'Models', 'Costs', 'System']
const number = n => n == null ? 'Unknown' : n.toLocaleString('en-US')
const usd = n => !Number.isSafeInteger(n) ? 'Unknown' : '$' + (n / 1e9).toFixed(9).replace(/0{1,7}$/, '')
const when = t => t == null ? 'Unknown' : new Date(t * 1000).toLocaleString()
const sum = (rows, field) => rows.reduce((n, r) => n + r[field], 0)
let forecastsMissing = false
let active = views[0], token = '', request, data, download, projectionRequest
const el = (tag, value, cls) => {
  const node = document.createElement(tag)
  if (value != null) node.textContent = value
  if (cls) node.className = cls
  return node
}
function stats(entries) {
  const grid = el('div', null, 'grid')
  for (const [name, value] of entries) {
    const item = el('div', null, 'stat')
    item.append(el('span', name, 'hint'), el('b', value))
    grid.append(item)
  }
  $('content').append(grid)
}
function section(title, hint) {
  const card = el('article')
  card.append(el('h2', title))
  if (hint) card.append(el('p', hint))
  $('content').append(card)
  return card
}
function table(title, columns, rows, hint) {
  const card = section(title, hint)
  if (!rows.length) return card.append(el('p', 'No observations in this selection.'))
  const scroll = el('div', null, 'scroll')
  scroll.tabIndex = 0
  const t = el('table')
  t.setAttribute('aria-label', title)
  t.createTHead().insertRow()
  for (const c of columns) t.tHead.rows[0].append(el('th', c))
  const body = t.createTBody()
  for (const row of rows) {
    const tr = body.insertRow()
    for (const value of row) tr.insertCell().textContent = value
  }
  scroll.append(t)
  card.append(scroll)
}
function render() {
  projectionRequest?.abort()
  $('content').replaceChildren()
  for (const b of $('views').children) b.setAttribute('aria-pressed', b.textContent === active)
  $('filters').hidden = live || active === 'System'
  if (live) return renderLive()
  const rows = data.groups.filter(r => r.date >= $('from').value && r.date <= $('through').value &&
    (!$('agent').value || r.agent === $('agent').value) && (!$('model').value || r.model === $('model').value))
  const usage = rows.map(r => r.usage)
  const tokens = sum(usage, 'tokens'), events = sum(usage, 'events')
  const estimates = usage.filter(u => u.estimated_nano_usd != null)
  const unpriced = sum(usage, 'unpriced_tokens')
  if (active === 'System') {
    stats([['Coverage', data.coverage], ['Pending deliveries', number(data.pending)],
           ['Conflicts', number(data.conflicts)], ['Undated', number(data.unknown_time)]])
    table('Import history', ['Measure', 'Value'], Object.entries(data.source_lifetime).map(([k, v]) =>
      [k.replaceAll('_', ' '), k === 'last_import' ? when(v) : number(v)]),
      'Lifetime diagnostics for this store. Shared reports can omit local scanner results.')
    return
  }
  stats([['Tokens', number(tokens)], ['Events', number(events)], ['Unpriced tokens', number(unpriced)],
         ['API estimate', estimates.length ? usd(sum(estimates, 'estimated_nano_usd')) : 'Unknown']])
  if (!rows.length) return section('No matching usage', 'Change the filters or import usage for this period.')
  if (active === 'Overview') {
    const daily = new Map()
    for (const r of rows) daily.set(r.date, (daily.get(r.date) || 0) + r.usage.tokens)
    const chart = el('div', null, 'chart')
    const max = Math.max(1, ...daily.values())
    const start = $('from').value, end = $('through').value
    const card = section('Daily tokens', 'Select a bar to see that day. Empty days have no recorded activity.')
    for (let d = start, i = 0; d <= end && i < 31; i++, d = nextDay(d, 1)) {
      const value = daily.get(d) || 0, date = d
      const button = el('button')
      button.title = date + ' · ' + number(value) + ' tokens'
      button.setAttribute('aria-label', button.title)
      button.onclick = () => { $('from').value = $('through').value = date; active = 'Usage'; render() }
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
      const rect = document.createElementNS(svg.namespaceURI, 'rect')
      const height = value * 100 / max
      rect.setAttribute('y', (100 - height) + '%')
      rect.setAttribute('height', height + '%')
      rect.setAttribute('width', '100%')
      svg.append(rect)
      button.append(svg)
      chart.append(button)
    }
    const labels = el('div', null, 'bar hint')
    labels.append(el('span', start), el('span', end))
    card.append(chart, labels)
  }
  if (active === 'Costs') {
    table('API-equivalent estimates', ['Day','Agent','Model','Unpriced','Estimate'],
      rows.map(r => [r.date, r.agent, r.model, number(r.usage.unpriced_tokens), usd(r.usage.estimated_nano_usd)]),
      'Estimated from priced classes only. Price version ' + (data.pricing_version ?? 'unavailable') + '.')
    if (data.financial) {
      table('Recorded cash flows', ['Measure','USD'], Object.entries(data.financial)
        .filter(([k]) => k.endsWith('_nano_usd')).map(([k,v]) => [k.replace('_nano_usd','').replaceAll('_',' '),usd(v)]),
        'Full authorized interval. Usage filters do not allocate payments.')
    } else section('Payments unavailable','A token estimate cannot establish an invoice or a subscription payment.')
    return
  }
  if (active === 'Workloads') {
    if (!data.detail || data.detail_truncated) return section('Details unavailable',
      data.detail_truncated ? 'More than 256 groups. Select a shorter reporting interval at startup.' :
        'Enable --workloads on the historical API to include private groups.')
    const selection = data.detail.filter(r => r.date >= $('from').value && r.date <= $('through').value &&
      (!$('agent').value || r.agent === $('agent').value) && (!$('model').value || r.model === $('model').value))
    table('Projects and sessions', ['Date','Agent','Model','Project','Session','Workload','Corrected','Tokens'],
      selection.map(r => [r.date, r.agent, r.model, r.project ?? 'Unknown', r.session ?? 'Unknown',
                         r.workload ?? 'Unknown', number(r.corrected), number(r.usage.tokens)]),
      'Numbers are local to this response. Only credited events appear here.')
    return
  }
  if (active === 'Usage') {
    table('Usage by day', ['Day','Agent','Model','Events','Tokens'], rows.map(r =>
      [r.date, r.agent, r.model, number(r.usage.events), number(r.usage.tokens)]),
      'Includes accepted corrections. Project and session identifiers are unavailable in this aggregate report.')
    return
  }
  const models = new Map()
  for (const r of rows) {
    const key = r.agent + ' / ' + r.model
    const entry = models.get(key) || {events: 0, tokens: 0}
    entry.events += r.usage.events
    entry.tokens += r.usage.tokens
    models.set(key, entry)
  }
  table('Models', ['Agent / model','Events','Tokens','Tokens / event'], [...models].map(([key,v]) =>
    [key, number(v.events), number(v.tokens), number(Math.round(v.tokens / v.events))]),
    'An event may cover several requests. Versions and workload mix are unavailable for comparison.')
}
async function projections() {
  const card = section('Forecasts', 'Recent rate held constant until reset. Rates use percentage points per hour.')
  const message = el('p', 'Checking for private forecast history…')
  card.append(message)
  const unavailable = 'Forecasts are unavailable in this build or profile.'
  if (forecastsMissing) { message.textContent = unavailable; return }
  const control = new AbortController()
  projectionRequest = control
  try {
    const response = await fetch('/api/v1/forecast', {
      headers: {Authorization:'Bearer ' + token}, cache:'no-store', redirect:'error', signal:control.signal})
    if (control.signal.aborted) return
    if (response.status === 404) {
      forecastsMissing = true
      message.textContent = unavailable
      return
    }
    if (response.status === 401) { denied(); return }
    if (!response.ok) throw Error()
    const {meters} = await response.json()
    if (control.signal.aborted || !card.isConnected) return
    message.remove()
    if (!meters.length) return card.append(el('p', 'Waiting for a first observation.'))
    for (const meter of meters) {
      const name = meter.agent + ' / ' + meter.bucket + ' / ' + meter.window
      const p = meter.projection
      const support = number(meter.independent_windows) + ' observed window(s)'
      const label = name + ' · ' + support
      if (!p) {
        card.append(el('p', label + ' · Withheld · ' + meter.withheld.replaceAll('_',' ')))
        continue
      }
      const remaining = meter.observed_remaining_percent
      const sustainable = number(p.sustainable_points_per_hour)
      const pace = p.above_sustainable_rate ? 'Above sustainable pace' : 'Within sustainable pace'
      const current = number(remaining) + '% at ' + when(meter.observed_at)
      const duration = meter.reset - meter.observed_at
      const scenarios = [0.5, 1, 1.5].map(factor => {
        const speed = p.points_per_hour * factor
        const elapsed = speed > 0 ? Math.round(3600 * remaining / speed) : Infinity
        const deadline = factor === 1 ? p.exhaustion_at :
          remaining === 0 ? meter.observed_at : elapsed < duration ? meter.observed_at + elapsed : null
        const unused = Math.max(0, remaining - speed * duration / 3600)
        return [factor === 1 ? 'Recent' : factor + ' × recent', number(speed),
          deadline == null ? 'No exhaustion before reset' : when(deadline), number(unused) + '%']
      })
      table(label, ['Scenario','Points / hour','Exhaustion','Unused'], scenarios,
        current + ' · ' + pace + ' · Sustainable ' + sustainable + ' points / hour · Single-window estimate')
    }
  } catch {
    if (!control.signal.aborted) message.textContent = 'Forecast request failed. Retrying at the next refresh.'
  }
}
function renderLive() {
  const find = name => data.filter(r => r.name === name)
  const lookup = (name, r) => find(name).find(p => p.agent === r.agent && p.bucket === r.bucket && p.window === r.window)?.value
  const totals = find('ai_tokens_total')
  const health = find('ai_collector_up')
  const quotas = find('ai_quota_available')
  stats([['Classified tokens', number(sum(totals, 'value'))],
         ['Unclassified', number(sum(find('ai_unclassified_tokens_total'), 'value'))],
         ['Readers up', health.filter(r => r.value).length + ' / ' + health.length],
         ['Fresh meters', number(quotas.filter(r => r.value).length)]])
  if (active === 'Activity') {
    table('Since exporter start', ['Agent','Model','Class','Tokens'],
      totals.map(r => [r.agent, r.model, r.type, number(r.value)]),
      'Recovery is separate. Active session duration and context occupancy are unavailable.')
  } else if (active === 'Subscriptions') {
    table('Subscription meters',['Agent','Bucket','Window','Remaining','Reset'],quotas.map(r => {
      const ratio = lookup('ai_quota_remaining_ratio', r)
      const units = lookup('ai_quota_remaining_units', r)
      return [r.agent,r.bucket,r.window, !r.value ? 'Unavailable' : ratio == null ? number(units) + ' units' :
        number(ratio * 100) + '%', when(lookup('ai_quota_reset_timestamp_seconds', r))]
    }), 'Each window is independent. Reset times use the browser time zone.')
    projections()
  } else {
    table('Readers', ['Agent','Status','Last check','Last activity','Recovered tokens'],health.map(r =>
      [r.agent, r.value ? 'Up' : 'Down', when(lookup('ai_collector_last_success_timestamp_seconds',r)),
       when(lookup('ai_collector_last_event_timestamp_seconds',r)), number(lookup('ai_recovered_tokens_total',r))]))
  }
}
function parseScrape(text) {
  const rows = []
  for (const line of text.split('\n')) {
    const match = /^(ai_[a-z_]+)\{([^}]*)\} ([0-9.e+-]+)$/.exec(line)
    if (!match) continue
    const row = {name: match[1], value: Number(match[3])}
    for (const [,key,value] of match[2].matchAll(/(agent|model|type|bucket|window)="([^"]*)"/g)) row[key] = value
    rows.push(row)
  }
  return rows
}
function nextDay(day, n) {
  const d = new Date(day + 'T00:00:00Z')
  d.setUTCDate(d.getUTCDate() + n)
  return d.toISOString().slice(0,10)
}
function reset() {
  if (live) return
  for (const id of ['from', 'through']) {
    const node = $(id)
    node.min = data.since
    node.max = nextDay(data.until, -1)
    node.value = id === 'from' ? node.min : node.max
  }
  refreshChoices(false)
}
function refreshChoices(preserve) {
  for (const id of ['agent', 'model']) {
    const selected = $(id).value
    const choices = new Set(data.groups.map(g => g[id]))
    $(id).replaceChildren(new Option('All', ''))
    for (const value of choices) $(id).add(new Option(value, value))
    if (preserve && choices.has(selected)) $(id).value = selected
  }
}
function lock() {
  projectionRequest?.abort()
  request?.abort()
  token = ''
  data = download = null
  $('content').replaceChildren()
  $('scope').textContent = $('secret').value = $('status').textContent = ''
  $('agent').replaceChildren()
  $('model').replaceChildren()
  $('workspace').hidden = $('lock').hidden = true
  $('login').hidden = false
  $('secret').focus()
}
function denied() {
  lock()
  $('status').textContent = 'Access denied. Check your token.'
}
async function refresh() {
  if (!token || request) return
  const control = new AbortController()
  request = control
  const timer = setTimeout(() => control.abort(), 8000)
  try {
    const result = await fetch(live ? '/metrics' : '/api/v1/usage/daily', {
      headers: {Authorization:'Bearer ' + token}, cache:'no-store', redirect:'error', signal:control.signal})
    if (control.signal.aborted) throw Error()
    if (result.status === 401) { denied(); return }
    if (!result.ok) throw Error()
    const raw = await result.text()
    if (control.signal.aborted) throw Error()
    const fresh = live ? parseScrape(raw) : JSON.parse(raw)
    if (!live && !Number.isSafeInteger(fresh.total.tokens)) {
      lock()
      $('status').textContent = 'Token count exceeds browser precision. Use the CLI report.'
      return
    }
    const changed = !data || fresh.since !== data.since || fresh.until !== data.until
    data = fresh
    download = raw
    if (changed) reset()
    else if (!live) refreshChoices(true)
    $('scope').textContent = (live ? 'Process counters' :
      data.scope + ' · ' + data.zone + ' · ' + data.coverage) + ' · Read ' + new Date().toLocaleTimeString()
    $('status').textContent = ''
    $('login').hidden = true
    $('workspace').hidden = $('lock').hidden = false
    render()
  } catch {
    if (token) {
      $('status').textContent = data ? 'Refresh failed. Last data may be stale. Select Refresh to retry.' :
        'Service temporarily unavailable. Try again.'
      $('lock').hidden = false
    }
  } finally { clearTimeout(timer); request = null }
}
$('mode').textContent = $('title').textContent = live ? 'Live activity' : 'Usage history'
$('credential').textContent = live ? 'Scrape token' : 'Report token'
$('download').textContent = live ? 'Download scrape' : 'Full report · JSON'
for (const name of views) {
  const b = el('button',name)
  b.onclick = () => { active = name; render() }
  $('views').append(b)
}
$('login').onsubmit = e => {
  e.preventDefault()
  if (request) return
  token = $('secret').value
  $('secret').value = ''
  refresh()
}
$('lock').onclick = lock
$('refresh').onclick = refresh
$('reset').onclick = () => { reset(); render() }
$('filters').onchange = () => {
  if (!$('from').checkValidity() || !$('through').checkValidity() || !$('from').value ||
      !$('through').value || $('from').value > $('through').value) reset()
  render()
}
$('download').onclick = () => {
  const link = el('a')
  link.href = URL.createObjectURL(new Blob([download],{type:live?'text/plain':'application/json'}))
  link.download = live ? 'metrics.txt' : 'usage.json'
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 1000)
}
root.dataset.theme = matchMedia('(prefers-color-scheme:dark)').matches ? 'dark' : 'light'
$('theme').onclick = () => {root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark'}
window.addEventListener('pagehide',lock)
if (live) setInterval(() => { if (!document.hidden) refresh() }, 5000)
