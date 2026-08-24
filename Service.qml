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
  readonly property bool alert: Model.hasAlert(status)

  function refresh() {
    if (root.busy) return
    inflightPollEpoch = statusEpoch
    statusProcess.running = false
    statusProcess.running = true
  }

  function applyActionStdout(text) {
    if (!text || !String(text).trim()) return false
    const parsed = Model.parseStatus(text)
    if (!parsed || parsed.ok === false || !parsed.self) return false
    root.status = parsed
    root.installed = true
    root.lastError = parsed.error || ""
    return true
  }

  function run(args) {
    root.statusEpoch += 1
    actionProcess.command = ["hearth", "--json"].concat(args)
    root.busy = true
    actionProcess.running = true
  }

  function pairCreate() { run(["pair", "create"]) }
  function pairJoin(code) { run(["pair", "join", code]) }
  function pairConfirm() { run(["pair", "confirm"]) }
  function pairCancel() { run(["pair", "cancel"]) }
  function grant(id, minutes) { run(["grant", id, "--minutes", String(minutes)]) }
  function lockDevice(id) { run(["lock", id]) }
  function unlockDevice(id) { run(["unlock", id]) }
  function pushUpdate(id) { run(["update", "push", id]) }
  function askMore(minutes) { run(["ask", "--minutes", String(minutes)]) }
  function setLimit(id, minutes) { run(["policy", "set", id, "--limit", String(minutes)]) }
  function setBedtime(id, bedtime) { run(["policy", "set", id, "--bedtime", bedtime]) }

  property Timer poll: Timer {
    interval: 2000
    running: true
    repeat: true
    onTriggered: root.refresh()
  }

  property Process statusProcess: Process {
    command: ["hearth", "status", "--json"]
    running: true
    stdout: StdioCollector {
      onStreamFinished: {
        if (root.busy) return
        if (inflightPollEpoch !== statusEpoch) return
        const parsed = Model.parseStatus(text)
        root.status = parsed
        root.installed = parsed.ok !== false || parsed.self !== undefined
        root.lastError = parsed.error || ""
      }
    }
    stderr: StdioCollector {
      onStreamFinished: {
        if (text && text.length) root.lastError = text.trim()
      }
    }
    onExited: function(code) {
      if (code !== 0 && !root.installed) root.lastError = "hearthd is not running"
    }
  }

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
