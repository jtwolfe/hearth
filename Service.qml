import QtQuick
import Quickshell.Io
import "Model.js" as Model

QtObject {
  id: root

  property var settings: ({})
  property var status: ({
    ok: false,
    role: "parent",
    self: {},
    devices: [],
    pairing: null,
    asks: [],
    mesh_ready: false
  })
  property bool installed: false
  property bool busy: false
  property string lastError: ""
  property int statusEpoch: 0
  property int inflightPollEpoch: 0
  property bool hintLocked: false
  property string hintReason: ""
  property int hintGen: 0
  readonly property bool alert: Model.hasAlert(status)
  readonly property bool selfLocked: !!(status.self && status.self.locked === true)
  readonly property int refreshIntervalSec: intSetting("refreshIntervalSec", 2, 1, 60)

  function setting(name, fallback) {
    var value = settings ? settings[name] : undefined
    return value === undefined || value === null ? fallback : value
  }

  function intSetting(name, fallback, min, max) {
    var n = parseInt(String(setting(name, fallback)), 10)
    if (!isFinite(n)) n = fallback
    if (n < min) n = min
    if (n > max) n = max
    return n
  }

  function refresh() {
    if (root.busy) return
    if (statusProcess.running) return
    inflightPollEpoch = statusEpoch
    statusProcess.running = true
  }

  function applyActionStdout(text) {
    if (!text || !String(text).trim()) return false
    const parsed = Model.parseStatus(text)
    if (!parsed || parsed.ok === false || !parsed.self) return false
    root.hintLocked = false
    root.hintReason = ""
    root.status = parsed
    root.installed = true
    root.lastError = parsed.error || ""
    return true
  }

  function applyLockPayload(payloadJson) {
    try {
      const p = JSON.parse(payloadJson)
      const gen = Number(p.gen)
      // Same rule as lock::hint_is_stale: ignore in-flight lock after unlock.
      if (!isNaN(gen) && gen <= root.hintGen) return
      if (!isNaN(gen)) root.hintGen = gen
      root.hintLocked = p.locked === true
      root.hintReason = p.reason || ""
      if (!root.hintLocked) root.hintReason = ""
    } catch (e) {
      root.hintLocked = false
      root.hintReason = ""
    }
  }

  function failOpen() {
    root.hintLocked = false
    root.hintReason = ""
    root.hintGen = root.hintGen + 1
    root.status = Model.parseStatus("")
  }

  // Fail-open this poll only if it is still current, or hearthd died mid-action.
  // A status process that started before lock()/unlock() must not wipe action stdout.
  function shouldFailOpen() {
    return root.busy || inflightPollEpoch === statusEpoch
  }

  // Secrets (words, tickets, override codes, message bodies) go on stdin, never argv.
  function runRpc(obj) {
    root.statusEpoch += 1
    actionProcess.payload = JSON.stringify(obj) + "\n"
    actionProcess.command = ["hearth", "--json", "rpc"]
    root.busy = true
    if (actionProcess.running) actionProcess.running = false
    actionProcess.running = true
  }

  function pairCreate() { runRpc({ method: "pair_create" }) }
  function pairJoin(code) { runRpc({ method: "pair_join", code: String(code) }) }
  function pairJoinWords(words, code) {
    runRpc({ method: "pair_join", code: String(code), words: String(words) })
  }
  function pairConfirm() { runRpc({ method: "pair_confirm" }) }
  function pairCancel() { runRpc({ method: "pair_cancel" }) }
  function grant(id, minutes, askId) {
    var obj = { method: "grant", id: id, minutes: minutes }
    if (askId) obj.ask_id = String(askId)
    runRpc(obj)
  }
  function deny(askId) { runRpc({ method: "deny", ask_id: String(askId) }) }
  function lockDevice(id) { runRpc({ method: "lock", id: id }) }
  function unlockDevice(id) { runRpc({ method: "unlock", id: id }) }
  function pushUpdate(id) { runRpc({ method: "update_push", id: id }) }
  function askMore(minutes) { runRpc({ method: "ask", minutes: minutes }) }
  function setLimit(id, minutes) { runRpc({ method: "policy_set", id: id, limit: minutes }) }
  function setBedtime(id, bedtime) { runRpc({ method: "policy_set", id: id, bedtime: bedtime }) }
  function setSchedule(id, json) {
    var schedule
    try {
      schedule = JSON.parse(json)
    } catch (e) {
      root.lastError = "invalid schedule"
      return
    }
    runRpc({ method: "policy_set", id: id, schedule: schedule })
  }
  function overrideGenerate(id) { runRpc({ method: "override_generate", id: id }) }
  function overrideRedeem(code) { runRpc({ method: "override_redeem", code: String(code) }) }
  function copyText(text) {
    if (!text) return
    copyProcess.command = ["wl-copy", "--sensitive", "--", text]
    copyProcess.running = true
  }
  function message(id, text) { runRpc({ method: "message_send", id: id, body: String(text) }) }
  function messageRead(id) { runRpc({ method: "message_read", id: id }) }
  function leave() { runRpc({ method: "leave" }) }
  function forget(id) { runRpc({ method: "forget", id: id }) }

  property Timer poll: Timer {
    interval: root.selfLocked || root.hintLocked ? 500 : (root.refreshIntervalSec * 1000)
    running: true
    repeat: true
    onTriggered: root.refresh()
  }

  property Process statusProcess: Process {
    command: ["hearth", "status", "--json"]
    running: true
    stdout: StdioCollector {
      onStreamFinished: {
        if (!text || !String(text).trim()) {
          if (root.shouldFailOpen()) root.failOpen()
          return
        }
        const parsed = Model.parseStatus(text)
        if (!parsed || parsed.ok === false || !parsed.self) {
          if (root.shouldFailOpen()) {
            root.failOpen()
            if (parsed && parsed.error) root.lastError = parsed.error
          }
          return
        }
        if (root.busy) return
        if (inflightPollEpoch !== statusEpoch) return
        root.hintLocked = false
        root.hintReason = ""
        root.status = parsed
        root.installed = true
        root.lastError = parsed.error || ""
      }
    }
    stderr: StdioCollector {
      onStreamFinished: {
        if (text && text.length) root.lastError = text.trim()
      }
    }
    onExited: function(code) {
      if (code !== 0) {
        if (!root.installed) root.lastError = "hearthd is not running"
        if (root.shouldFailOpen()) root.failOpen()
      }
    }
  }

  property Process copyProcess: Process {}

  property Process actionProcess: Process {
    property string payload: ""
    stdinEnabled: true
    stdout: StdioCollector {
      onStreamFinished: {
        if (!root.applyActionStdout(text)) root.refresh()
      }
    }
    stderr: StdioCollector {
      onStreamFinished: {
        root.busy = false
        if (text && text.length) root.lastError = text.trim()
      }
    }
    onStarted: {
      if (payload) {
        write(payload)
        payload = ""
      }
    }
    onExited: function() {
      root.busy = false
    }
  }
}
