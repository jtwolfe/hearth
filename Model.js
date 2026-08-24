.pragma library

function parseStatus(raw) {
  try {
    return JSON.parse(raw)
  } catch (e) {
    return { ok: false, error: "invalid json", devices: [], self: {} }
  }
}

function remaining(device) {
  if (!device) return 0
  var cap = (device.limit_minutes || 0) + (device.extra_minutes || 0)
  return Math.max(0, cap - (device.minutes_today || 0))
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
  if (pairing.guest_name && String(pairing.guest_name).length)
    return pairing.guest_name
  return shortId(pairing.guest_id || pairing.guest_endpoint)
}

function hasAlert(status) {
  if (!status || !status.devices) return false
  if (status.asks && status.asks.length) return true
  for (var i = 0; i < status.devices.length; i++) {
    var d = status.devices[i]
    if (d.role === "child" && (d.locked || d.update_available)) return true
  }
  return false
}
