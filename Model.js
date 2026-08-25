.pragma library

function parseStatus(raw) {
  try {
    return JSON.parse(raw)
  } catch (e) {
    return { ok: false, error: "invalid json", devices: [], self: {} }
  }
}

function hasDailyCap(device) {
  return !!(device && device.limit_minutes > 0)
}

function remaining(device) {
  if (!hasDailyCap(device)) return 0
  var cap = todayCap(device)
  return Math.max(0, cap - (device.minutes_today || 0))
}

function remainingLabel(device) {
  if (!device) return ""
  if (!hasDailyCap(device)) return "No daily cap"
  return formatMinutes(remaining(device)) + " left today"
}

function todayCap(device) {
  if (!hasDailyCap(device)) return 0
  return (device.limit_minutes || 0) + (device.extra_minutes || 0)
}

function lockReasonLabel(device) {
  if (!device) return ""
  return device.lock_reason || ""
}

function unreadCount(status) {
  if (!status) return 0
  if (status.unread) return status.unread
  var n = 0
  var devices = status.devices || []
  for (var i = 0; i < devices.length; i++) n += threadUnread(devices[i])
  return n
}

function threadUnread(device) {
  var msgs = (device && device.messages) || []
  var n = 0
  for (var i = 0; i < msgs.length; i++) {
    if (msgs[i] && msgs[i].read === false) n++
  }
  return n
}

function threadTail(device, n) {
  var msgs = (device && device.messages) || []
  n = n || 5
  if (msgs.length <= n) return msgs
  return msgs.slice(msgs.length - n)
}

function lookupDevice(status, id) {
  if (!status || !id) return null
  var self = status.self || {}
  if (self.id === id || self.endpoint_id === id) return self
  var devices = status.devices || []
  for (var i = 0; i < devices.length; i++) {
    if (devices[i].id === id || devices[i].endpoint_id === id) return devices[i]
  }
  return null
}

function deviceLabel(d) {
  if (!d) return ""
  var user = String(d.name || "").trim()
  var host = String(d.hostname || "").trim()
  if (user && host && user !== host) return user + "@" + host
  return user || host || shortId(d.id)
}

function messageByline(msg, status) {
  if (!msg) return ""
  var d = lookupDevice(status, msg.from)
  var label = deviceLabel(d)
  return label || shortId(msg.from)
}

function threadVisible(device, selfId, perSide) {
  var msgs = (device && device.messages) || []
  perSide = perSide || 5
  var mine = []
  var theirs = []
  for (var i = 0; i < msgs.length; i++) {
    if (msgs[i].from === selfId) mine.push(i)
    else theirs.push(i)
  }
  mine = mine.slice(-perSide)
  theirs = theirs.slice(-perSide)
  var keep = {}
  for (i = 0; i < mine.length; i++) keep[mine[i]] = true
  for (i = 0; i < theirs.length; i++) keep[theirs[i]] = true
  var out = []
  for (i = 0; i < msgs.length; i++) {
    if (keep[i]) out.push(msgs[i])
  }
  return out
}

function latestUnreadBody(status, selfId) {
  if (!status) return ""
  var latest = ""
  var devices = status.devices || []
  for (var i = 0; i < devices.length; i++) {
    var msgs = devices[i].messages || []
    for (var j = 0; j < msgs.length; j++) {
      var m = msgs[j]
      if (!m) continue
      if (m.read === false && m.from && m.from !== selfId) latest = m.body || ""
    }
  }
  return latest
}

var WEEKDAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
var WEEKDAY_LABELS = { mon: "Mon", tue: "Tue", wed: "Wed", thu: "Thu", fri: "Fri", sat: "Sat", sun: "Sun" }

function weekdayKeys() { return WEEKDAYS }

function weekdayLabel(day) { return WEEKDAY_LABELS[day] || day }

function clone(obj) {
  return JSON.parse(JSON.stringify(obj || {}))
}

function defaultDayPlan() {
  return {
    windows: [{ start: "07:00", end: "20:30" }],
    bedtime: "20:30",
    wake: "07:00",
    cap_minutes: 120
  }
}

function defaultSchedule(tz) {
  var w = {}
  var p = defaultDayPlan()
  for (var i = 0; i < WEEKDAYS.length; i++) w[WEEKDAYS[i]] = clone(p)
  return { timezone: tz || "Local", weekdays: w }
}

function normalizePlan(p) {
  p = p || {}
  var windows = []
  if (Array.isArray(p.windows)) {
    for (var i = 0; i < p.windows.length; i++) {
      windows.push({ start: p.windows[i].start || "", end: p.windows[i].end || "" })
    }
  }
  return {
    windows: windows,
    bedtime: p.bedtime || "",
    wake: p.wake || "",
    cap_minutes: p.cap_minutes || 0
  }
}

function cloneSchedule(s) {
  var out = defaultSchedule(s && s.timezone)
  if (!s || !s.weekdays) return out
  for (var i = 0; i < WEEKDAYS.length; i++) {
    var k = WEEKDAYS[i]
    if (s.weekdays[k]) out.weekdays[k] = normalizePlan(s.weekdays[k])
  }
  if (s.timezone) out.timezone = s.timezone
  return out
}

function dayPlan(schedule, day) {
  if (!schedule || !schedule.weekdays || !schedule.weekdays[day]) return defaultDayPlan()
  return schedule.weekdays[day]
}

function patchDay(schedule, day, fields) {
  var s = cloneSchedule(schedule)
  var p = s.weekdays[day] || defaultDayPlan()
  if (fields.bedtime !== undefined) p.bedtime = fields.bedtime
  if (fields.wake !== undefined) p.wake = fields.wake
  if (fields.cap_minutes !== undefined) p.cap_minutes = fields.cap_minutes
  if (fields.windows !== undefined) p.windows = fields.windows
  s.weekdays[day] = p
  return s
}

function copyPlanToDays(schedule, fromDay, days) {
  var s = cloneSchedule(schedule)
  var p = clone(s.weekdays[fromDay] || defaultDayPlan())
  for (var i = 0; i < days.length; i++) s.weekdays[days[i]] = clone(p)
  return s
}

function addWindow(schedule, day) {
  var s = cloneSchedule(schedule)
  var p = s.weekdays[day] || defaultDayPlan()
  p.windows = (p.windows || []).concat([{ start: p.wake || "07:00", end: p.bedtime || "20:30" }])
  s.weekdays[day] = p
  return s
}

function removeWindow(schedule, day, index) {
  var s = cloneSchedule(schedule)
  var p = s.weekdays[day] || defaultDayPlan()
  p.windows = (p.windows || []).filter(function(_, i) { return i !== index })
  s.weekdays[day] = p
  return s
}

function setWindow(schedule, day, index, start, end) {
  var s = cloneSchedule(schedule)
  var p = s.weekdays[day] || defaultDayPlan()
  if (!p.windows) p.windows = []
  if (!p.windows[index]) p.windows[index] = { start: "", end: "" }
  if (start !== undefined) p.windows[index].start = start
  if (end !== undefined) p.windows[index].end = end
  s.weekdays[day] = p
  return s
}

function parseHhmm(s) {
  if (s === undefined || s === null) return null
  s = String(s).trim()
  if (!s) return ""
  var m = s.match(/^(\d{1,2}):(\d{2})$/)
  if (!m) return null
  var h = parseInt(m[1], 10)
  var min = parseInt(m[2], 10)
  if (h > 23 || min > 59) return null
  return (h < 10 ? "0" : "") + h + ":" + (min < 10 ? "0" : "") + min
}

function normalizePlanTimes(p, dayLabel) {
  p = normalizePlan(p)
  if (p.bedtime) {
    var b = parseHhmm(p.bedtime)
    if (b === null) return { error: (dayLabel || "") + " bedtime must be HH:MM" }
    p.bedtime = b
  }
  if (p.wake) {
    var w = parseHhmm(p.wake)
    if (w === null) return { error: (dayLabel || "") + " wake must be HH:MM" }
    p.wake = w
  }
  for (var i = 0; i < (p.windows || []).length; i++) {
    var ws = parseHhmm(p.windows[i].start)
    var we = parseHhmm(p.windows[i].end)
    if (!ws || !we) return { error: (dayLabel || "") + " window must be HH:MM-HH:MM" }
    p.windows[i] = { start: ws, end: we }
  }
  return { plan: p }
}

function normalizeSchedule(s) {
  var out = cloneSchedule(s)
  for (var i = 0; i < WEEKDAYS.length; i++) {
    var k = WEEKDAYS[i]
    var r = normalizePlanTimes(out.weekdays[k], weekdayLabel(k))
    if (r.error) return { ok: false, error: r.error }
    out.weekdays[k] = r.plan
  }
  return { ok: true, schedule: out }
}

function scheduleSummary(device) {
  if (!device) return ""
  var bed = device.bedtime || "off"
  var cap = device.limit_minutes ? formatMinutes(device.limit_minutes) : "no cap"
  return "Bedtime " + bed + " · " + cap
}

function formatMinutes(n) {
  n = Math.max(0, Math.floor(n || 0))
  var h = Math.floor(n / 60)
  var m = n % 60
  if (h === 0) return m + "m"
  if (m === 0) return h + "h"
  return h + "h " + m + "m"
}

function pathLabel(path) {
  if (path === "lan") return "LAN"
  if (path === "direct") return "Direct"
  if (path === "relay") return "Relay"
  return "Offline"
}

function heroPhrase(index) {
  var phrases = [
    "Keeping the house",
    "Counting minutes",
    "Watching systems",
    "Tending evenings",
    "Guarding bedtimes"
  ]
  return phrases[Math.abs(index || 0) % phrases.length]
}

function shortId(id) {
  if (!id) return ""
  return String(id).slice(0, 8)
}

function guestLabel(pairing) {
  if (!pairing) return ""
  var user = String(pairing.guest_name || "").trim()
  var host = String(pairing.guest_hostname || "").trim()
  if (user && host && user !== host) return user + "@" + host
  if (user) return user
  if (host) return host
  return shortId(pairing.guest_id || pairing.guest_endpoint)
}

function hasAlert(status) {
  if (!status) return false
  if (unreadCount(status) > 0) return true
  if (status.asks && status.asks.length) return true
  if (!status.devices) return false
  for (var i = 0; i < status.devices.length; i++) {
    var d = status.devices[i]
    if (d.role === "child" && (d.locked || d.update_available)) return true
  }
  return false
}

function hhmmFromIso(iso) {
  if (!iso) return ""
  var d = new Date(iso)
  if (isNaN(d.getTime())) return ""
  var h = d.getHours()
  var m = d.getMinutes()
  return (h < 10 ? "0" : "") + h + ":" + (m < 10 ? "0" : "") + m
}

function overrideExpired(o) {
  if (!o || !o.expires_at) return false
  var t = Date.parse(o.expires_at)
  return !isNaN(t) && t <= Date.now()
}

function overrideLine(device) {
  var o = device && device.override
  if (!o) return ""
  if (o.used) {
    var at = hhmmFromIso(o.used_at)
    return at ? "Used at " + at : "Used"
  }
  if (overrideExpired(o)) return "Expired"
  if (!o.code) return ""
  var mins = o.minutes || 30
  var until = hhmmFromIso(o.expires_at)
  var line = "Override  " + o.code + "  ·  " + mins + "m"
  if (until) line += "  ·  until " + until
  return line
}

function overrideCanCopy(device) {
  var o = device && device.override
  return !!(o && o.code && !o.used && !overrideExpired(o))
}

function overrideNeedsSync(device) {
  var o = device && device.override
  if (!o || !o.code || o.used || o.acked) return false
  return !overrideExpired(o)
}

function overrideMinutes(device) {
  var o = device && device.override
  return (o && o.minutes) ? o.minutes : 30
}
