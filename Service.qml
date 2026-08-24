import QtQuick
import Quickshell.Io
import "Model.js" as Model

QtObject {
  id: root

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

  function run(args) {
    root.statusEpoch += 1
    actionProcess.command = ["hearth", "--json"].concat(args)
    root.busy = true
    actionProcess.running = true
  }

  function pairCreate() { run(["pair", "create"]) }
  function pairJoin(code) { run(["pair", "join", code]) }
  function pairJoinWords(words, code) {
    run(["pair", "join", "--words", String(words), "--code", String(code)])
  }
  function pairConfirm() { run(["pair", "confirm"]) }
  function pairCancel() { run(["pair", "cancel"]) }
  function grant(id, minutes, askId) {
    var args = ["grant", id, "--minutes", String(minutes)]
    if (askId) args.push("--ask-id", String(askId))
    run(args)
  }
  function deny(askId) { run(["deny", askId]) }
  function lockDevice(id) { run(["lock", id]) }
  function unlockDevice(id) { run(["unlock", id]) }
  function pushUpdate(id) { run(["update", "push", id]) }
  function askMore(minutes) { run(["ask", "--minutes", String(minutes)]) }
  function setLimit(id, minutes) { run(["policy", "set", id, "--limit", String(minutes)]) }
  function setBedtime(id, bedtime) { run(["policy", "set", id, "--bedtime", bedtime]) }
  function setSchedule(id, json) { run(["policy", "set", id, "--json", json]) }
  function overrideGenerate(id) { run(["override", "generate", id]) }
  function overrideRedeem(code) { run(["override", "redeem", code]) }
  function copyText(text) {
    if (!text) return
    copyProcess.command = ["wl-copy", "--sensitive", "--", text]
    copyProcess.running = true
  }
  function message(id, text) { run(["message", "send", id, "--text", String(text)]) }
  function messageRead(id) { run(["message", "read", id]) }

  property Timer poll: Timer {
    interval: root.selfLocked || root.hintLocked ? 500 : 2000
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
    onExited: function() {
      root.busy = false
    }
  }
}
