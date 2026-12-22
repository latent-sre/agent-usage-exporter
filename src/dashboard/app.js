'use strict'
const $ = id => document.getElementById(id)
const root = document.documentElement
const live = root.dataset.mode === 'live'
const mode = live ? {
  endpoint: '/api/v1/usage/live', title: 'Live activity', credential: 'Scrape token', download: 'Download fresh scrape',
  views: {activity: 'Activity', sessions: 'Sessions', subscriptions: 'Subscriptions', system: 'System'}
} : {
  endpoint: '/api/v1/usage/daily', title: 'Usage history', credential: 'Report token', download: 'Full report · JSON',
  views: {overview: 'Overview', usage: 'Usage', workloads: 'Workloads', models: 'Models', costs: 'Costs', system: 'System'}
}
const number = n => n == null ? 'Unknown' : n.toLocaleString('en-US')
function usd(n) {
  if (!Number.isSafeInteger(n)) return 'Unknown'
  const digits = String(Math.abs(n)).padStart(10, '0')
  return (n < 0 ? '$-' : '$') + digits.slice(0, -9) + '.' + digits.slice(-9).replace(/0{1,7}$/, '')
}
function formatRate(n) {
  if (n == null) return 'Unknown'
  if (n > 0 && n < 0.000001) return '<0.000001'
  return n.toLocaleString('en-US', {maximumFractionDigits: 6})
}
const words = key => key.replaceAll('_', ' ')
const when = t => t == null ? 'Unknown' : new Date(t * 1000).toLocaleString()
const sum = (rows, field) => rows.reduce((n, r) => n + r[field], 0)
let forecastsMissing = false
let active = Object.keys(mode.views)[0], token = '', request, data, reportText, projectionRequest, scrapeRequest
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
function selected(row, fields) {
  return row.date >= $('from').value && row.date <= $('through').value &&
    fields.every(key => !$(key).value || String(row[key] ?? 'unknown') === $(key).value)
}
function render() {
  projectionRequest?.abort()
  $('content').replaceChildren()
  for (const b of $('views').children) b.setAttribute('aria-pressed', b.dataset.view === active)
  $('filters').hidden = live || active === 'system'
  if (live) return renderLive()
  const detailAvailable = Array.isArray(data.detail) && !data.detail_truncated
  const detail = (active === 'workloads' || active === 'models') && detailAvailable
  $('taskFilter').hidden = $('workloadFilter').hidden = $('projectFilter').hidden = !detail
  const fields = detail ? ['agent', 'model', 'workload', 'project', 'task'] : ['agent', 'model']
  const rows = (detail ? data.detail : data.groups).filter(r => selected(r, fields))
  const fullScope = $('from').value === data.since && $('through').value === nextDay(data.until, -1) &&
    fields.every(key => !$(key).value)
  const usage = rows.map(r => r.usage)
  const tokens = sum(usage, 'tokens'), events = sum(usage, 'events')
  // A fully covered empty interval can have a known zero with no groups.
  // A filter cannot inherit that evidence from the full statement.
  const priced = usage.filter(u => u.estimated_nano_usd != null)
  const estimate = fullScope ? data.total.estimated_nano_usd :
    priced.length ? sum(priced, 'estimated_nano_usd') : null
  const unpriced = sum(usage, 'unpriced_tokens')
  if (active === 'system') {
    stats([['Coverage', data.coverage], ['Pending deliveries', number(data.pending)],
           ['Oldest pending', data.oldest_pending_seconds == null ? 'Unavailable' : number(data.oldest_pending_seconds) + ' s'],
           ['Corrected events', number(data.corrected_events)], ['Conflicts', number(data.conflicts)],
           ['Undated', number(data.unknown_time)], ['Deleted', number(data.deleted)]])
    table('Import history', ['Measure', 'Value'], Object.entries(data.source_lifetime).map(([k, v]) =>
      [words(k), k === 'last_import' ? when(v) : number(v)]),
      'Lifetime diagnostics for this store. Shared reports can omit local scanner results.')
    return
  }
  stats([['Tokens', number(tokens)], ['Events', number(events)], ['Unpriced tokens', number(unpriced)],
         ['API estimate', usd(estimate)]])
  const incomplete = usage.some(u => u.incomplete_events == null) ? null : sum(usage, 'incomplete_events')
  if (incomplete !== 0 || data.coverage === 'partial' || data.pending > 0) {
    const issues = []
    if (incomplete == null) issues.push('Quantity coverage is unknown.')
    else if (incomplete) issues.push('Missing token classes in ' + number(incomplete) + ' of ' + number(events) +
      ' selected events. Totals include known quantities only.')
    if (data.coverage === 'partial') issues.push('Report coverage is partial. See System for exclusions.')
    if (data.pending > 0) issues.push('Pending deliveries in this report scope · ' + number(data.pending))
    section('Coverage limits', issues.join(' '))
  }
  if (!detailAvailable && (active === 'workloads' || active === 'models')) {
    section('Details unavailable', data.detail_truncated
      ? 'Detail limit exceeded. Select a shorter reporting interval at startup.'
      : 'Enable --workloads on the historical API to include private groups.')
    if (active === 'workloads') return
  }
  if (!rows.length && active !== 'costs') return data.groups.length
    ? section('No matching usage', 'Change the filters or import usage for this period.')
    : section('No recorded usage', 'This interval has no credited events. Check coverage under System.')
  if (active === 'overview') {
    const daily = new Map()
    for (const r of rows) daily.set(r.date, (daily.get(r.date) || 0) + r.usage.tokens)
    const chart = el('div', null, 'chart')
    const max = Math.max(1, ...daily.values())
    const start = $('from').value, end = $('through').value
    const card = section('Daily tokens', 'Select a bar to see that day. Empty days have no recorded activity.')
    for (let d = start; d <= end; d = nextDay(d, 1)) {
      const value = daily.get(d) || 0, date = d
      const button = el('button')
      button.title = date + ' · ' + number(value) + ' tokens'
      button.setAttribute('aria-label', button.title)
      button.onclick = () => { $('from').value = $('through').value = date; active = 'usage'; render() }
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
      const rect = document.createElementNS(svg.namespaceURI, 'rect')
      const height = value * 100 / max
      rect.setAttribute('y', (100 - height) + '%')
      rect.setAttribute('height', height + '%')
      rect.setAttribute('width', '100%')
      svg.append(rect)
      button.append(svg)
      chart.append(button)
      if (d === end) break
    }
    const labels = el('div', null, 'bar hint')
    labels.append(el('span', start), el('span', end))
    card.append(chart, labels)
  }
  if (active === 'costs') {
    table('API-equivalent estimates', ['Day','Agent','Model','Unpriced','Estimate'],
      rows.map(r => [r.date, r.agent, r.model, number(r.usage.unpriced_tokens), usd(r.usage.estimated_nano_usd)]),
      'Estimated from priced classes only. Price version ' + (data.pricing_version ?? 'unavailable') + '.')
    if (data.financial) statement(data.financial, fullScope)
    else section('Payments unavailable','No matching statement returned. Check the account and dates or retry the report.')
    return
  }
  if (active === 'workloads') {
    if (data.work_unmatched) section('Unmatched work rules',
      number(data.work_unmatched) + ' rules had no matching credit in the full reporting period.')
    table('Projects and sessions', ['Date','Agent','Model','Project','Task','Session','Workload','Corrected','Tokens'],
      rows.map(r => [r.date, r.agent, r.model, r.project ?? 'Unknown', r.task ?? 'Unknown', r.session ?? 'Unknown',
                         r.workload ?? 'Unknown', number(r.corrected), number(r.usage.tokens)]),
      'Numbers are local to this response. Only credited events appear here.')
    return
  }
  if (active === 'usage') {
    if (fullScope && data.by_provider) {
      table('Recorded providers', ['Provider', 'Tokens'], Object.entries(data.by_provider).map(([k, v]) => [k, number(v)]),
        'Full interval, already included above. Missing means no route. Unknown means unrecognized or disputed evidence.')
    } else if (!fullScope) section('Provider totals hidden', 'Reset the filters for the full authorized breakdown.')
    table('Usage by day', ['Day','Agent','Model','Events','Tokens'], rows.map(r =>
      [r.date, r.agent, r.model, number(r.usage.events), number(r.usage.tokens)]),
      'Includes accepted corrections. Project and session identifiers are unavailable in this aggregate report.')
    return
  }
  if (active !== 'models') return
  function compare(title, groups, byWorkload) {
    const models = new Map()
    for (const r of groups) {
      const labels = [r.agent, r.model]
      if (byWorkload) labels.unshift(r.workload ?? 'Unknown')
      const key = labels.join(' / ')
      const entry = models.get(key) || {labels, events: 0, tokens: 0, incomplete: 0}
      entry.incomplete = entry.incomplete == null || r.usage.incomplete_events == null
        ? null : entry.incomplete + r.usage.incomplete_events
      entry.events += r.usage.events
      entry.tokens += r.usage.tokens
      models.set(key, entry)
    }
    const headers = ['Agent', 'Model', 'Incomplete events', 'Events', 'Known tokens', 'Known tokens / event']
    if (byWorkload) headers.unshift('Workload')
    table(title, headers, [...models.values()].map(v =>
      [...v.labels, number(v.incomplete), number(v.events), number(v.tokens), number(v.events ? Math.round(v.tokens / v.events) : null)]),
      byWorkload ? 'Compare similar workloads only. Unknown groups lack a workload label. Version attribution is unavailable.' :
        'An event may cover several requests. Compare sample sizes before drawing conclusions.')
  }
  compare('Models', rows, false)
  if (detailAvailable) {
    compare('Models by workload', rows, true)
  }
}
function statement(bill, fullScope) {
  const period = data.since + ' through ' + nextDay(data.until, -1) + ' · ' + data.zone
  const categories = ['subscriptions', 'charges', 'credits', 'payments', 'net']
  table('Recorded cash flows', ['Measure','USD'], categories.map(key => [key, usd(bill[key + '_nano_usd'])]),
    period + ' · Payments are separate from net. Filters cannot allocate these amounts.')
  if (!fullScope) return section('Comparison hidden', 'Reset the filters to compare the full statement period.')
  if (bill.over_budget !== undefined) {
    const decision = bill.over_budget == null ? 'Budget unknown' :
      bill.over_budget ? 'Statement budget exceeded' : 'Within statement budget'
    section(decision, bill.over_budget == null
      ? 'Check that the period has ended and charges, subscriptions and credits are complete.'
      : 'Based on net charges for the full statement period. Payments are separate.')
  }
  const gaps = bill.comparison_gaps ?? []
  if (gaps.length) {
    const reasons = {
      "period_open": "Wait for the exclusive end of the billing period.",
      "scan_before_period_end": "Import each active input after the period ends. Check the host clock and any retired sources.",
      "incomplete_scan": "Finish the scan and check for lost tails or import bounds that exclude part of the period.",
      "unsettled_usage": "Resolve unfinished OpenCode steps or missing settlement evidence.",
      "missing_scanner_evidence": "Check for missing scans, hybrid deliveries or ledger migrations. Reconcile the original inputs in a fresh ledger.",
      "unresolved_baseline": "Reconcile the missing prefix of a cumulative Codex observation.",
      "missing_quantities": "Check whether every required token quantity is known.",
      "unpriced_tokens": "Check effective prices by date, provider, model and token class.",
      "disputed_evidence": "Review competing revisions or undated suppressions.",
      "undated_usage": "Resolve unknown event dates before assigning usage to a month.",
      "unbounded_exclusions": "Review invalid or ambiguous rows whose effect cannot be bounded to a period.",
      "deleted_usage": "Review suppressed usage inside the period.",
      "incomplete_statement": "Supply charges, subscriptions and credits, including explicit zeroes where known.",
      "unpriced_interval": "Check for a consistent price throughout the usage interval, even when it falls entirely inside the statement."
    }
    const card = section('Comparison withheld', 'The recorded amounts and any partial estimate remain separate.')
    const list = el('ul')
    for (const gap of gaps) list.append(el('li', reasons[gap] ?? words(gap)))
    card.append(list)
    return
  }
  const point = bill.estimate_minus_net_nano_usd
  const low = bill.difference_min_nano_usd, high = bill.difference_max_nano_usd
  const ratio = bill.estimate_to_net_ratio
  let result
  if (Number.isSafeInteger(point)) {
    result = usd(point) + (ratio == null ? '' : ' · Estimate / net ' + formatRate(ratio) + ' ×')
  } else if (Number.isSafeInteger(low) && Number.isSafeInteger(high)) {
    result = usd(low) + ' to ' + usd(high) + ' · Intervals crossing the period boundary ' + number(bill.uncertain_intervals)
  } else return section('Comparison unavailable', 'Check the full JSON report for precise amounts and coverage.')
  section('API estimate minus net', result + '. This calculation cannot establish cash savings.')
}
function read(path, control) {
  return fetch(path, {headers: {Authorization:'Bearer ' + token},
    cache:'no-store', redirect:'error', signal:control.signal})
}
function showBacktest(name, backtest) {
  if (!backtest) return
  const scores = [['Recent', backtest.recent], ['Same weekday', backtest.same_weekday_utc]]
  const excluded = Object.entries(backtest.excluded ?? {}).filter(([,count]) => count > 0)
    .map(([reason, count]) => words(reason) + ' · ' + number(count))
  const hint = 'One decision per eligible window at the third reading. Support counts the windows behind the last issued prediction. Timing uses the first observed zero.' +
    (excluded.length ? ' Excluded windows — ' + excluded.join(', ') + '.' : '')
  table('Forecast history · ' + name, ['Method','Eligible','Support windows','Withheld','False warnings','Missed exhaustions','Timed','Mean error'],
    scores.map(([method, score]) => [method, number(score.windows), number(score.support_windows), number(score.withheld),
      number(score.false_warnings), number(score.missed_exhaustions), number(score.timed),
      score.timed ? number(score.absolute_error_seconds / score.timed) + ' s' : 'Unknown']), hint)
  if (!backtest.calibration) return
  const methods = [['Recent', backtest.calibration.recent], ['Same weekday', backtest.calibration.same_weekday_utc]]
  const pct = n => n == null ? 'Unknown' : number(n * 100) + '%'
  table('Warning calibration · ' + name, ['Method','Decision','Windows','Exhausted','Observed rate','95% interval','Next estimate'],
    methods.flatMap(([method, result]) => [['Warned', result.warning], ['No warning', result.no_warning]].map(([decision, bucket]) =>
      [method, decision, number(bucket.windows), number(bucket.exhausted), pct(bucket.rate),
        bucket.wilson_95?.map(pct).join(' – ') ?? 'Unknown', pct(bucket.next_probability)])),
    'Chance of exhaustion by reset for the same early decision. Small samples give wide intervals. Next estimate includes one prior outcome of each kind.')
  table('Probability errors · ' + name, ['Method','Tested','Calibrated','Binary'],
    methods.map(([method, result]) => [method, number(result.tested), number(result.brier), number(result.binary_brier)]),
    'Mean squared probability error on later windows, using only earlier outcomes. Lower is better. Compare within a row.')
}
// Activity and the recorder are sampled separately. A refresh can straddle
// a reset or a refill. Keep the scores but do not join conflicting evidence.
function projectionGap(scope, meter) {
  if (!meter.projection) return words(meter.withheld)
  if (data.forecast_recorder_up === false) return 'recorder unavailable'
  if (data.readers[meter.agent]?.quota_up === false) return 'quota feed unavailable'
  const reading = data.meters.find(r => r.scope === scope && r.agent === meter.agent &&
    r.bucket === meter.bucket && r.window === meter.window)
  if (!reading) return null
  if (!reading.available || reading.ambiguous) return 'live balance unavailable'
  if (reading.reset !== meter.reset) return 'live and recorded windows differ'
  // Forecast percentages are rounded to six decimal places. The recorder
  // may skip a more recent receipt if its balance has not changed.
  if (reading.ratio == null || meter.observed_remaining_percent == null ||
      Math.abs(reading.ratio * 100 - meter.observed_remaining_percent) > 0.000001)
    return 'live and recorded balances differ'
  return null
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
    const response = await read('/api/v1/forecast', control)
    if (control.signal.aborted) return
    if (response.status === 404) {
      forecastsMissing = true
      message.textContent = unavailable
      return
    }
    if (response.status === 401) { denied(); return }
    if (!response.ok) throw Error()
    const {meters, scope, invalid_rows, incomplete_tail} = await response.json()
    if (control.signal.aborted || !card.isConnected) return
    message.hidden = true
    if (invalid_rows || incomplete_tail) card.append(el('p', 'History has gaps. Inspect the recorder.'))
    if (!meters.length) return card.append(el('p', 'Waiting for a first observation.'))
    for (const meter of meters) {
      const name = (scope ?? 'Unknown scope') + ' / ' + meter.agent + ' / ' + meter.bucket + ' / ' + meter.window
      const projection = meter.projection
      const support = number(meter.independent_windows) + ' observed window(s)'
      const label = name + ' · ' + support
      const gap = projectionGap(scope, meter)
      if (gap) {
        section(label, 'Withheld · ' + gap)
        showBacktest(name, meter.backtest)
        continue
      }
      const pace = projection.above_sustainable_rate ? 'Above sustainable pace' : 'Within sustainable pace'
      const current = 'Recorded ' + number(meter.observed_remaining_percent) + '% at ' + when(meter.observed_at) +
        ' · Reset ' + when(meter.reset)
      const scenarios = (projection.scenarios ?? []).map(scenario => [
        scenario.multiplier === 1 ? 'Recent' : number(scenario.multiplier) + ' × recent',
        formatRate(scenario.points_per_hour),
        scenario.exhaustion_at == null ? 'No exhaustion before reset' : when(scenario.exhaustion_at),
        number(scenario.unused_percent) + '%'])
      const weekday = projection.same_weekday_utc
      const history = weekday?.points_per_hour == null ? 'Weekday comparison unavailable' :
        'Same UTC weekday ' + formatRate(weekday.points_per_hour) + ' points / hour over ' +
          number(weekday.support_windows) + ' previous window(s)' +
          (weekday.above_historical_range ? ' · Above historical range' : '')
      table(label, ['Scenario','Points / hour','Exhaustion','Unused'], scenarios,
        current + ' · ' + pace + ' · Sustainable ' + formatRate(projection.sustainable_points_per_hour) +
        ' points / hour · Based on ' + number(projection.observations) + ' readings in ' +
        number(projection.support_windows) + ' window(s) · ' + history)
      showBacktest(name, meter.backtest)
    }
  } catch {
    if (control.signal.aborted) return
    message.hidden = false
    message.textContent = 'Forecast request failed. Retrying at the next refresh.'
  }
}
async function sessionView() {
  const reader = data.readers.claude
  stats([['Active user seconds', number(reader?.active_user_seconds)],
    ['Active CLI seconds', number(reader?.active_cli_seconds)]])
  const card = section('Claude Code sessions', 'Active counters cover this exporter process. They can overlap. Elapsed session time includes idle time.')
  const control = new AbortController()
  projectionRequest = control
  try {
    const response = await read('/api/v1/sessions', control)
    if (control.signal.aborted) return
    if (response.status === 401) { denied(); return }
    if (response.status === 404) {
      card.append(el('p', 'Session recording is off for this profile.'))
      return
    }
    if (!response.ok) throw Error()
    const view = await response.json()
    if (control.signal.aborted || !card.isConnected) return
    const context = c => c ? number(c.used) + ' / ' + number(c.limit) : 'Unknown'
    table('Latest session measurements', ['Session','CLI','Model','Workload','Elapsed ms','API wait ms','Context tokens'],
      view.sessions.map(s => [s.session, s.version, s.model, s.workload, number(s.elapsed_ms),
        number(s.api_ms), s.fresh ? context(s.context) : 'Stale']),
      'Session numbers are local to this report. Context uses the full window.')
    table('Workloads by CLI version', ['Workload','Model','CLI','Intervals','Elapsed ms','API intervals','API wait ms','Context samples','Peak context'],
      view.comparisons.map(g => [g.workload, g.model, g.version, number(g.totals.intervals),
        number(g.totals.elapsed_ms), number(g.totals.api_intervals), number(g.totals.api_ms),
        number(g.totals.context_intervals), context(g.totals.peak_context)]),
      'Excluded intervals · ' + number(view.excluded_intervals) + '. Compare matching workloads and models with similar coverage.')
  } catch {
    if (!control.signal.aborted) card.append(el('p', 'Session measurements unavailable. Check the recording.'))
  }
}

function renderLive() {
  if (active === 'sessions') return sessionView()
  const health = Object.entries(data.readers)
  const checks = []
  for (const [key, label] of [['up', 'File readers up'], ['native_up', 'Native OTLP up'], ['quota_up', 'Quota feeds up'], ['context_up', 'Context feeds up']]) {
    const reported = health.map(([, reader]) => reader[key]).filter(value => value != null)
    if (reported.length) checks.push([label, reported.filter(Boolean).length + ' / ' + reported.length])
  }
  const meters = data.meters.filter(r => r.available != null)
  stats([['Classified tokens', number(data.classified_tokens)],
         ['Unclassified', number(data.unclassified_tokens)],
         ...(checks.length ? checks : [['Reader checks', 'Unknown']]),
         ['Fresh meters', meters.length ? number(meters.filter(r => r.available).length) : 'Unknown']])
  if (active !== 'system' && data.quality === 'partial') {
    section('Partial coverage', 'Check System for reader health and excluded records before using these totals.')
  }
  if (active === 'activity') {
    table('Since exporter start', ['Agent','Model','Class','Tokens'],
      data.tokens.map(r => [r.agent, r.model, r.kind, number(r.value)]),
      'Recovery is separate. Active session duration and context occupancy are unavailable.')
    table('Recorded provider routes', ['Agent','Model','Provider','Class','Tokens'],
      (data.provider_tokens ?? []).map(r => [r.agent, r.model, r.provider, r.kind, number(r.value)]),
      'Already included in classified tokens. Routes may be absent and cannot identify a payer.')
    const events = health.filter(([,r]) => r.sessions_started != null || r.turns_completed != null || r.versions?.length)
    if (events.length) table('Session activity', ['Agent','Starts','Completed turns','Observed CLI versions'],
      events.map(([agent,r]) => [agent, number(r.sessions_started), number(r.turns_completed), r.versions?.join(', ') || 'Unknown']),
      'Counts since startup. A session start cannot establish whether a session is still open.' +
      (events.some(([,r]) => r.versions?.length > 1)
        ? ' Multiple CLI versions were observed for one agent. Totals cannot be split by version.' : ''))
  } else if (active === 'subscriptions') {
    table('Subscription meters',['Scope','Agent','Bucket','Window','Remaining','Observed','Reset'],data.meters.map(r => {
      const balance = r.ambiguous ? 'Ambiguous' : !r.available ? 'Stale or unavailable' :
        r.ratio != null ? number(r.ratio * 100) + '%' :
        r.units != null ? number(r.units) + ' units' : 'Unknown'
      return [r.scope, r.agent, r.bucket, r.window, balance, when(r.observed_at), when(r.reset)]
    }), 'Each scope and window is independent. Times use the browser time zone.')
    projections()
  } else if (active === 'system') {
    const state = value => value == null ? 'Unknown' : value ? 'Up' : 'Down'
    table('Readers', ['Agent','File reader','Token check','Native OTLP','Quota feed','Last file check','Last activity','Recovered tokens'],health.map(([agent,r]) =>
      [agent, state(r.up), state(r.tokens_up), state(r.native_up), state(r.quota_up), when(r.last_success), when(r.last_event), number(r.recovered)]),
      'Unknown means no check was reported. An expired balance can have a healthy quota feed.')
    table('Collection gaps', ['Agent','Parse errors','Accounting discrepancies'], health.map(([agent,r]) =>
      [agent, number(r.parse_errors), number(r.discrepancies)]), 'Counts since startup. Check the source before relying on partial totals.')
    const exclusions = health.flatMap(([agent,r]) =>
      Object.entries(r.exclusions ?? {}).map(([reason,n]) => [agent, words(reason), number(n)]))
    if (exclusions.length) table('Excluded records', ['Agent','Reason','Records'], exclusions,
      'Breakdown of accounting discrepancies since startup. Excluded records can include metadata. Their counts cannot measure lost tokens.')
    if (data.forecast_recorder_up != null) section('Forecast recorder', data.forecast_recorder_up
      ? 'Up' : 'Down · History may be incomplete. Check directory permissions and the recording limit.')
  }
}
function nextDay(day, n) {
  const d = new Date(day + 'T00:00:00Z')
  d.setUTCDate(d.getUTCDate() + n)
  return d.toISOString().slice(0,10)
}
function resetFilters() {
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
  for (const id of ['agent', 'model', 'workload', 'project', 'task']) {
    const prior = $(id).value
    const source = id === 'agent' || id === 'model' ? data.groups : data.detail ?? []
    const choices = new Set(source.map(g => String(g[id] ?? 'unknown')))
    $(id).replaceChildren(new Option('All', ''))
    for (const value of choices) $(id).add(new Option(value === 'unknown' ? 'Unknown' : value, value))
    // Ordinals have meaning inside a single response only.
    if (preserve && id !== 'project' && id !== 'task' && choices.has(prior)) $(id).value = prior
  }
}
function lock() {
  projectionRequest?.abort()
  request?.abort()
  scrapeRequest?.abort()
  token = ''
  data = reportText = null
  $('content').replaceChildren()
  $('scope').textContent = $('secret').value = $('status').textContent = ''
  for (const id of ['agent', 'model', 'workload', 'project', 'task']) $(id).replaceChildren()
  for (const id of ['from', 'through']) $(id).value = $(id).min = $(id).max = ''
  $('workspace').hidden = $('lock').hidden = true
  $('login').hidden = false
  $('secret').focus()
}
function denied() {
  lock()
  $('status').textContent = 'Access denied. Check your token.'
}
function refreshFailed(message, discard = false) {
  if (discard || !data) lock()
  $('status').textContent = (data ? 'Last data may be stale. ' : '') + message
}
async function refresh() {
  if (!token || request) return
  const control = new AbortController()
  request = control
  let replacing = false
  let failure = 'Could not reach the dashboard API. Check the connection and browser filters.'
  const timer = setTimeout(() => control.abort(), 8000)
  try {
    const result = await read(mode.endpoint, control)
    if (control.signal.aborted) throw Error()
    if (result.status === 401) { denied(); return }
    if (!result.ok) {
      const hint = result.status === 404 ? 'Check the dashboard address and server version.' :
        result.status === 429 ? 'The service is busy. Try again.' : 'The service could not supply this view. Try again.'
      refreshFailed('HTTP ' + result.status + '. ' + hint)
      return
    }
    const raw = await result.text()
    if (control.signal.aborted) throw Error()
    failure = 'Invalid response. Check the dashboard address and server version.'
    const fresh = JSON.parse(raw)
    if (live ? !Array.isArray(fresh.tokens) || !fresh.readers || !Array.isArray(fresh.meters) :
      !Array.isArray(fresh.groups) || !fresh.total) throw Error()
    if (!live && !Number.isSafeInteger(fresh.total.tokens)) {
      lock()
      $('status').textContent = 'Token count exceeds browser precision. Use the CLI report.'
      return
    }
    const changed = !data || fresh.since !== data.since || fresh.until !== data.until
    replacing = true
    data = fresh
    if (!live) reportText = raw
    if (changed) resetFilters()
    else if (!live) refreshChoices(true)
    $('scope').textContent = live
      ? data.scope + ' counters · ' + words(data.quality) + ' · Observed ' + when(data.observed_at)
      : data.scope + ' · ' + data.zone + ' · ' + data.coverage + ' · Read ' + new Date().toLocaleTimeString()
    $('status').textContent = ''
    render()
    $('login').hidden = true
    $('workspace').hidden = $('lock').hidden = false
  } catch {
    if (!token) return
    if (control.signal.aborted) failure = 'The request timed out. Check the connection and retry.'
    refreshFailed(failure, replacing)
  } finally { clearTimeout(timer); request = null }
}
$('mode').textContent = $('title').textContent = mode.title
$('credential').textContent = mode.credential
$('download').textContent = mode.download
for (const [id, name] of Object.entries(mode.views)) {
  const b = el('button',name)
  b.dataset.view = id
  b.onclick = () => { active = id; render() }
  $('views').append(b)
}
$('login').onsubmit = e => {
  e.preventDefault()
  if (request) return
  token = $('secret').value
  $('secret').value = ''
  if (!/^[!-~]{32,128}$/.test(token)) {
    lock()
    $('status').textContent = 'Use 32 to 128 visible ASCII characters without spaces.'
    return
  }
  refresh()
}
$('lock').onclick = lock
$('refresh').onclick = refresh
$('reset').onclick = () => { resetFilters(); render() }
$('filters').onchange = () => {
  if (!$('from').checkValidity() || !$('through').checkValidity() || !$('from').value ||
      !$('through').value || $('from').value > $('through').value) resetFilters()
  render()
}
$('download').onclick = async () => {
  let download = reportText
  if (live) {
    if (scrapeRequest) return
    const control = new AbortController()
    scrapeRequest = control
    const timer = setTimeout(() => control.abort(), 8000)
    try {
      const result = await read('/metrics', control)
      if (control.signal.aborted) return
      if (result.status === 401) { denied(); return }
      if (!result.ok) throw Error()
      download = await result.text()
      if (control.signal.aborted) return
    } catch {
      if (token) $('status').textContent = 'Download failed. Try again.'
      return
    } finally { clearTimeout(timer); scrapeRequest = null }
  }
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
