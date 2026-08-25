import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Ui
import "Model.js" as Model

Panel {
  id: root
  moduleName: "wolfe.hearth"
  ipcTarget: "wolfe.hearth"
  manageIpc: false

  // Injected by HearthBar.qml. The bar identifies popouts by the slot widget,
  // not this nested panel — same contract as omarchy.clock / omarchy.weather.
  property var anchorItem: null
  property var hostWidget: null
  readonly property var barIdentity: hostWidget || root

  property string focusSection: "list"
  property int deviceIndex: 0
  property int phraseIndex: 0
  property bool cursorActive: false
  property string joinCode: ""
  property string joinWords: ""
  property string joinTicket: ""
  property bool pairDetails: false
  property bool editorFocused: false
  property bool scheduleSaved: false
  property string screen: "home"
  property double dismissArmedAt: 0
  property string scheduleDeviceId: ""
  property string scheduleName: ""
  property string scheduleDay: "mon"
  property var scheduleDraft: ({})
  property int scheduleNonce: 0
  property bool confirmOpen: false
  property string confirmKind: ""
  property string confirmId: ""
  property string confirmLabel: ""
  readonly property var editPlan: {
    root.scheduleNonce
    return Model.dayPlan(root.scheduleDraft, root.scheduleDay)
  }
  readonly property bool scheduleScreen: root.screen === "schedule"

  readonly property color foreground: bar ? bar.foreground : Color.foreground
  readonly property color urgent: bar ? bar.urgent : Color.urgent
  readonly property color dim: Qt.darker(foreground, 1.55)
  readonly property string fontFamily: bar ? bar.fontFamily : Style.font.family
  readonly property color barIconColor: hearth.alert ? urgent : foreground
  readonly property var kids: (hearth.status.devices || []).filter(function(d) {
    return d.role === "child" && d.paired
  })
  readonly property var self: hearth.status.self || {}
  readonly property bool isParent: (hearth.status.role || self.role) === "parent"
  readonly property var pairing: hearth.status.pairing || null
  readonly property var qrRows: (pairing && pairing.qr) || []
  readonly property int qrSize: qrRows.length
  readonly property bool pairingHost: !!(hearth.status.pairing) && isParent
  readonly property bool pairingGuest: !!(hearth.status.pairing) && !isParent && self.paired !== true
  readonly property bool pairingJoin: root.screen === "pair-join" && !pairingGuest
  readonly property bool meshReady: hearth.status.mesh_ready === true
  readonly property var parentPeer: {
    var devices = hearth.status.devices || []
    var selfId = self.id || ""
    for (var i = 0; i < devices.length; i++) {
      if (devices[i].role === "parent" && devices[i].id !== selfId) return devices[i]
    }
    return null
  }
  readonly property string heroMeta: {
    if (!hearth.installed) return "hearthd is not running"
    if (isParent) return Model.heroPhrase(phraseIndex)
    if (self.paired) return Model.remainingLabel(self)
    return "Not in a household"
  }

  Service {
    id: hearth
    settings: root.settings
  }
  readonly property alias hearthService: hearth

  function close() {
    if (Date.now() < root.dismissArmedAt) return
    root.controller.hide()
  }

  function switchPanel(direction) {
    if (root.bar && typeof root.bar.switchPanelFrom === "function")
      return root.bar.switchPanelFrom(root.barIdentity, direction)
    return false
  }

  function refresh() { hearth.refresh() }

  function applyLockFromIpc(payloadJson) { hearth.applyLockPayload(payloadJson) }

  function pairFromIpc() {
    root.pairDetails = false
    root.armDismiss()
    Qt.callLater(function() { hearth.pairCreate() })
    root.open()
  }

  function lockSelf() {
    var id = (hearth.status.self && hearth.status.self.id) || (hearth.status.self && hearth.status.self.endpoint_id) || ""
    if (id) hearth.lockDevice(id)
  }

  function unlockSelf() {
    var id = (hearth.status.self && hearth.status.self.id) || (hearth.status.self && hearth.status.self.endpoint_id) || ""
    if (id) hearth.unlockDevice(id)
  }

  function armDismiss() {
    root.dismissArmedAt = Date.now() + 800
  }

  readonly property var pairingWords: (root.pairing && root.pairing.words) || []

  function openSchedule(device) {
    root.armDismiss()
    root.scheduleDeviceId = device.id
    root.scheduleName = device.name || Model.shortId(device.id)
    root.scheduleDraft = Model.cloneSchedule(device.schedule)
    root.scheduleDay = "mon"
    root.scheduleNonce = root.scheduleNonce + 1
    root.scheduleSaved = false
    root.screen = "schedule"
    Qt.callLater(root.fillScheduleFields)
  }

  function fillScheduleFields() {
    if (bedtimeField) bedtimeField.text = root.editPlan.bedtime || ""
    if (wakeField) wakeField.text = root.editPlan.wake || ""
  }

  function updateEditPlan(fields) {
    root.scheduleDraft = Model.patchDay(root.scheduleDraft, root.scheduleDay, fields)
    root.scheduleSaved = false
  }

  function commitTime(key, text) {
    var n = Model.parseHhmm(text)
    if (n === null) {
      hearth.lastError = key + " must be HH:MM"
      root.scheduleNonce = root.scheduleNonce + 1
      return
    }
    hearth.lastError = ""
    var fields = {}
    fields[key] = n
    root.updateEditPlan(fields)
  }

  function commitWindow(index, start, end) {
    if (start !== undefined && start !== null) {
      var ns = Model.parseHhmm(start)
      if (!ns) {
        hearth.lastError = "window must be HH:MM"
        root.scheduleNonce = root.scheduleNonce + 1
        return
      }
      start = ns
    }
    if (end !== undefined && end !== null) {
      var ne = Model.parseHhmm(end)
      if (!ne) {
        hearth.lastError = "window must be HH:MM"
        root.scheduleNonce = root.scheduleNonce + 1
        return
      }
      end = ne
    }
    hearth.lastError = ""
    root.scheduleDraft = Model.setWindow(root.scheduleDraft, root.scheduleDay, index, start, end)
    root.scheduleNonce = root.scheduleNonce + 1
  }

  function askForget(device) {
    root.armDismiss()
    root.confirmKind = "forget"
    root.confirmId = device.id
    root.confirmLabel = Model.deviceLabel(device)
    root.confirmOpen = true
    Qt.callLater(function() { if (confirmFocus) confirmFocus.forceActiveFocus() })
  }

  function askLeave() {
    root.armDismiss()
    root.confirmKind = "leave"
    root.confirmId = ""
    root.confirmLabel = ""
    root.confirmOpen = true
    Qt.callLater(function() { if (confirmFocus) confirmFocus.forceActiveFocus() })
  }

  function saveSchedule() {
    var n = Model.normalizeSchedule(root.scheduleDraft)
    if (!n.ok) {
      hearth.lastError = n.error
      return
    }
    root.scheduleDraft = n.schedule
    root.scheduleNonce = root.scheduleNonce + 1
    hearth.setSchedule(root.scheduleDeviceId, JSON.stringify(n.schedule))
    root.scheduleSaved = true
  }

  KeyboardPanel {
    id: panel
    anchorItem: root.anchorItem
    owner: root.barIdentity
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: panel.fittedContentWidth(Style.space(380))
    contentHeight: panel.fittedContentHeight(column.implicitHeight, Style.space(560))

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      blocked: root.scheduleScreen || root.pairingJoin || root.editorFocused || root.confirmOpen
      onMoveRequested: function(dx, dy) {
        if (!root.cursorActive) { root.cursorActive = true; return }
        if (dy !== 0 && kids.length) {
          root.deviceIndex = Math.max(0, Math.min(kids.length - 1, root.deviceIndex + dy))
        }
      }
      onActivateRequested: {}
      onCloseRequested: {
        if (root.confirmOpen) { root.confirmOpen = false; return }
        root.close()
      }
      onTabRequested: function(direction) { root.switchPanel(direction) }
      onTextKey: function(t) {
        if (t === "p" || t === "P") {
          root.pairDetails = false
          root.armDismiss()
          Qt.callLater(function() { hearth.pairCreate() })
        } else if (t === "r" || t === "R") hearth.refresh()
      }

      Flickable {
        id: panelFlick
        anchors.fill: parent
        contentWidth: width
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height

        Column {
          id: column
          width: panelFlick.width
          spacing: Style.space(12)

          PanelHero {
            width: parent.width
            title: "Hearth"
            meta: root.heroMeta
            foreground: root.foreground
            fontFamily: root.fontFamily
            iconComponent: Component {
              HearthIcon {
                iconSize: Style.font.display
                color: root.foreground
                ember: root.urgent
                badge: hearth.alert
              }
            }
          }

          Repeater {
            model: root.isParent && !root.pairingHost && !root.pairingGuest ? (hearth.status.asks || []) : []
            delegate: Rectangle {
              width: column.width
              implicitHeight: askCol.implicitHeight + Style.space(16)
              radius: Style.space(8)
              color: Qt.rgba(root.urgent.r, root.urgent.g, root.urgent.b, 0.12)
              Column {
                id: askCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.margins: Style.space(12)
                spacing: Style.space(8)
                Text {
                  text: modelData.leave
                    ? ((modelData.from_name || modelData.from) + " asked to leave this household")
                    : ((modelData.from_name || modelData.from) + " asked for " + modelData.minutes + " more minutes")
                  color: root.foreground
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.bodySmall
                  wrapMode: Text.WordWrap
                  width: parent.width
                }
                Row {
                  spacing: Style.space(8)
                  Button {
                    visible: !!modelData.leave
                    text: "Allow"
                    onClicked: hearth.forget(modelData.from)
                  }
                  Button {
                    visible: !modelData.leave
                    text: "Grant"
                    onClicked: hearth.grant(modelData.from, modelData.minutes, modelData.id)
                  }
                  Button {
                    text: "Deny"
                    onClicked: hearth.deny(modelData.id)
                  }
                }
              }
            }
          }

          Repeater {
            model: root.screen === "home" && root.isParent && !root.pairingHost ? root.kids : []
            delegate: Item {
              width: column.width
              implicitHeight: kidCol.implicitHeight + Style.space(8)
              property var kid: modelData
              Column {
                id: kidCol
                width: parent.width
                spacing: Style.space(4)
                RowLayout {
                  width: parent.width
                  Text {
                    text: Model.deviceLabel(kid) + (Model.threadUnread(kid) ? (" · " + Model.threadUnread(kid)) : "")
                    color: root.foreground
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.body
                    Layout.fillWidth: true
                  }
                  Text {
                    text: modelData.online ? (modelData.place || "online") : "offline"
                    color: root.dim
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.caption
                  }
                }
                Text {
                  text: modelData.locked ? "Screen locked" : (modelData.app_title || "Idle")
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.bodySmall
                  elide: Text.ElideRight
                  width: parent.width
                }
                Text {
                  text: Model.formatMinutes(modelData.minutes_today) + " / " + Model.formatMinutes((modelData.limit_minutes || 0) + (modelData.extra_minutes || 0))
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
                Text {
                  width: parent.width
                  wrapMode: Text.WordWrap
                  text: Model.scheduleSummary(kid)
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
                Row {
                  spacing: Style.space(8)
                  Button {
                    text: modelData.locked ? "Unlock" : "Lock"
                    onClicked: modelData.locked ? hearth.unlockDevice(modelData.id) : hearth.lockDevice(modelData.id)
                  }
                  Button {
                    text: "+30m"
                    onClicked: hearth.grant(modelData.id, 30)
                  }
                  Button {
                    visible: !!modelData.update_available
                    text: "Update"
                    onClicked: hearth.pushUpdate(modelData.id)
                  }
                  Button {
                    text: "Schedule"
                    onClicked: root.openSchedule(kid)
                  }
                  Button {
                    text: "Remove"
                    onClicked: root.askForget(kid)
                  }
                }
                Repeater {
                  model: Model.threadVisible(kid, root.self.id, 5)
                  Column {
                    width: kidCol.width
                    spacing: 0
                    Text {
                      width: parent.width
                      text: Model.messageByline(modelData, hearth.status)
                      color: root.dim
                      font.family: root.fontFamily
                      font.pixelSize: Style.font.caption
                    }
                    Text {
                      width: parent.width
                      wrapMode: Text.WordWrap
                      text: modelData.body || ""
                      color: modelData.from === root.self.id ? root.dim : root.foreground
                      font.family: root.fontFamily
                      font.pixelSize: Style.font.bodySmall
                    }
                  }
                }
                Row {
                  width: parent.width
                  spacing: Style.space(8)
                  TextField {
                    id: kidMsg
                    width: Math.max(Style.space(80), parent.width - Style.space(80))
                    placeholderText: "Message"
                    onActiveFocusChanged: {
                      root.editorFocused = activeFocus
                      if (activeFocus) hearth.messageRead(kid.id)
                    }
                  }
                  Button {
                    text: "Send"
                    onClicked: {
                      var t = kidMsg.text
                      if (!t || !String(t).trim()) return
                      hearth.message(kid.id, t)
                      kidMsg.text = ""
                    }
                  }
                }
                Text {
                  visible: !!modelData.update_error
                  text: modelData.update_error || ""
                  color: root.urgent
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                  wrapMode: Text.WordWrap
                  width: parent.width
                }
                Text {
                  visible: !!Model.overrideLine(modelData)
                  width: parent.width
                  wrapMode: Text.WordWrap
                  text: Model.overrideLine(modelData)
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
                Text {
                  visible: Model.overrideNeedsSync(modelData)
                  width: parent.width
                  wrapMode: Text.WordWrap
                  text: "will work once this system is online once"
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
                Row {
                  spacing: Style.space(8)
                  Button {
                    visible: Model.overrideCanCopy(modelData)
                    text: "Copy"
                    onClicked: hearth.copyText(modelData.override.code)
                  }
                  Button {
                    text: "New code"
                    onClicked: hearth.overrideGenerate(modelData.id)
                  }
                }
              }
            }
          }

          Button {
            visible: root.screen === "home" && root.isParent && !root.pairingHost
            text: "Pair a system"
            onClicked: {
              root.pairDetails = false
              root.armDismiss()
              Qt.callLater(function() { hearth.pairCreate() })
            }
          }

          Column {
            visible: root.screen === "home" && !root.isParent
            width: parent.width
            spacing: Style.space(8)
            Text {
              visible: !!self.paired
              width: parent.width
              wrapMode: Text.WordWrap
              text: Model.deviceLabel(self)
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
            }
            Text {
              visible: !!self.paired
              width: parent.width
              wrapMode: Text.WordWrap
              text: Model.scheduleSummary(self)
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Button {
              visible: !!self.paired
              text: "Ask for 30 more minutes"
              onClicked: hearth.askMore(30)
            }
            TextField {
              id: childOverrideField
              width: parent.width
              placeholderText: "Override code"
              password: true
              onActiveFocusChanged: root.editorFocused = activeFocus
              onAccepted: {
                hearth.overrideRedeem(text)
                text = ""
              }
            }
            Button {
              text: "Redeem"
              onClicked: {
                hearth.overrideRedeem(childOverrideField.text)
                childOverrideField.text = ""
              }
            }
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "bypasses lock for " + Model.overrideMinutes(self) + " minutes"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Column {
              visible: !!self.paired
              width: parent.width
              spacing: Style.space(8)
              Text {
                text: Model.deviceLabel(root.parentPeer) || "Messages"
                color: root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.body
              }
              Repeater {
                model: Model.threadVisible(root.parentPeer, root.self.id, 5)
                Column {
                  width: parent.width
                  spacing: 0
                  Text {
                    width: parent.width
                    text: Model.messageByline(modelData, hearth.status)
                    color: root.dim
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.caption
                  }
                  Text {
                    width: parent.width
                    wrapMode: Text.WordWrap
                    text: modelData.body || ""
                    color: modelData.from === root.self.id ? root.dim : root.foreground
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.bodySmall
                  }
                }
              }
              Row {
                width: parent.width
                spacing: Style.space(8)
                TextField {
                  id: childMsg
                  width: Math.max(Style.space(80), parent.width - Style.space(80))
                  placeholderText: "Message"
                  onActiveFocusChanged: {
                    root.editorFocused = activeFocus
                    if (activeFocus && root.parentPeer && root.parentPeer.id)
                      hearth.messageRead(root.parentPeer.id)
                  }
                }
                Button {
                  text: "Send"
                  onClicked: {
                    var t = childMsg.text
                    if (!t || !String(t).trim()) return
                    if (!root.parentPeer || !root.parentPeer.id) return
                    hearth.message(root.parentPeer.id, t)
                    childMsg.text = ""
                  }
                }
              }
            }
            Text {
              visible: !!self.paired && hearth.status.pending_leave === true
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Waiting for a parent to allow leave"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Button {
              visible: !!self.paired && hearth.status.pending_leave !== true
              text: "Ask to leave"
              onClicked: root.askLeave()
            }
            Button {
              visible: !self.paired && !root.pairingGuest
              text: "Join household"
              onClicked: {
                root.armDismiss()
                root.screen = "pair-join"
              }
            }
          }

          Column {
            visible: root.pairingHost && !root.scheduleScreen
            width: parent.width
            spacing: Style.space(8)
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "On the other system tap Join household, then type these words and the session code. No ports to open."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Text {
              visible: root.pairingHost && !root.meshReady
              width: parent.width
              wrapMode: Text.WordWrap
              text: "waiting for relay…"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Text {
              text: (root.pairing && root.pairing.code) || "…"
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.heading
            }
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Session code"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Grid {
              id: wordGrid
              width: parent.width
              columns: 4
              rowSpacing: Style.space(4)
              columnSpacing: Style.space(8)
              Repeater {
                model: root.pairingWords
                Text {
                  required property int index
                  required property var modelData
                  width: Math.max(Style.space(60), Math.floor((wordGrid.width - Style.space(24)) / 4))
                  wrapMode: Text.NoWrap
                  elide: Text.ElideRight
                  text: (index + 1) + ". " + modelData
                  color: root.foreground
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
              }
            }
            Text {
              visible: root.pairingWords.length === 0 && !!(root.pairing && root.pairing.host_id)
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Word list needs a full endpoint id — use More details."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Button {
              text: root.pairDetails ? "Hide details" : "More details"
              onClicked: {
                root.armDismiss()
                root.pairDetails = !root.pairDetails
              }
            }
            Rectangle {
              id: qrCanvas
              visible: root.pairDetails && root.qrSize > 0
              readonly property int moduleSize: root.qrSize > 0
                ? Math.max(2, Math.floor(Style.space(180) / root.qrSize))
                : 0
              width: root.qrSize * moduleSize
              height: width
              color: "white"
              radius: Style.space(4)
              Grid {
                anchors.fill: parent
                columns: root.qrSize
                Repeater {
                  model: root.qrSize * root.qrSize
                  Rectangle {
                    required property int index
                    readonly property int matrixRow: Math.floor(index / root.qrSize)
                    readonly property int matrixColumn: index % root.qrSize
                    width: qrCanvas.moduleSize
                    height: qrCanvas.moduleSize
                    color: (root.qrRows[matrixRow] && root.qrRows[matrixRow].charAt(matrixColumn) === "1") ? "#111111" : "transparent"
                  }
                }
              }
            }
            Text {
              visible: root.pairDetails && !!(root.pairing && root.pairing.ticket)
              width: parent.width
              wrapMode: Text.WrapAnywhere
              text: (root.pairing && root.pairing.ticket) || ""
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Button {
              visible: root.pairDetails && !!(root.pairing && root.pairing.ticket)
              text: "Copy ticket"
              onClicked: hearth.copyText(root.pairing.ticket)
            }
            Text {
              visible: !!(root.pairing && root.pairing.guest_id)
              width: parent.width
              wrapMode: Text.WordWrap
              text: Model.guestLabel(root.pairing)
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Button {
              visible: !!(root.pairing && root.pairing.guest_id)
              text: "Trust this system"
              onClicked: hearth.pairConfirm()
            }
            Button {
              text: "Cancel"
              onClicked: {
                root.armDismiss()
                root.pairDetails = false
                hearth.pairCancel()
                root.screen = "home"
              }
            }
          }

          Column {
            visible: root.pairingGuest && !root.scheduleScreen
            width: parent.width
            spacing: Style.space(8)
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Trust this system"
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
            }
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: Model.guestLabel(root.pairing)
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Button {
              text: "Trust this system"
              onClicked: hearth.pairConfirm()
            }
            Button {
              text: "Cancel"
              onClicked: {
                root.armDismiss()
                hearth.pairCancel()
                root.screen = "home"
              }
            }
          }

          Column {
            visible: root.pairingJoin && !root.scheduleScreen
            width: parent.width
            spacing: Style.space(8)
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Type the 24 words from the parent, then the session code."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            TextArea {
              id: wordsField
              width: parent.width
              wrapMode: TextEdit.Wrap
              placeholderText: "word one two three …"
              onActiveFocusChanged: root.editorFocused = activeFocus
              onTextChanged: root.joinWords = text
            }
            TextField {
              id: codeField
              width: parent.width
              placeholderText: "Session code"
              onActiveFocusChanged: root.editorFocused = activeFocus
              onTextChanged: root.joinCode = text
            }
            Button {
              text: "Join household"
              onClicked: {
                root.armDismiss()
                var ticket = String(root.joinTicket || "").trim()
                var words = String(root.joinWords || "").trim()
                var code = String(root.joinCode || "").trim()
                if (ticket) hearth.pairJoin(ticket)
                else hearth.pairJoinWords(words, code)
              }
            }
            Button {
              text: root.pairDetails ? "Hide details" : "More details"
              onClicked: {
                root.armDismiss()
                root.pairDetails = !root.pairDetails
              }
            }
            TextField {
              visible: root.pairDetails
              width: parent.width
              placeholderText: "hearth1:…"
              onActiveFocusChanged: root.editorFocused = activeFocus
              onTextChanged: root.joinTicket = text
            }
            Button {
              text: "Back"
              onClicked: {
                root.pairDetails = false
                root.screen = "home"
              }
            }
          }

          Column {
            visible: root.scheduleScreen
            width: parent.width
            spacing: Style.space(8)

            Button {
              text: "Back"
              onClicked: {
                root.armDismiss()
                root.screen = "home"
              }
            }
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Schedule · " + (root.scheduleName || "")
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
            }
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Times are on the child's clock."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Flow {
              width: parent.width
              spacing: Style.space(6)
              Repeater {
                model: Model.weekdayKeys()
                Button {
                  text: Model.weekdayLabel(modelData)
                  selected: root.scheduleDay === modelData
                  onClicked: {
                    if (bedtimeField) root.commitTime("bedtime", bedtimeField.text)
                    if (wakeField) root.commitTime("wake", wakeField.text)
                    root.scheduleDay = modelData
                    root.scheduleNonce = root.scheduleNonce + 1
                    root.scheduleSaved = false
                    Qt.callLater(root.fillScheduleFields)
                  }
                }
              }
            }
            Flow {
              width: parent.width
              spacing: Style.space(6)
              Button {
                text: "Weekdays"
                onClicked: {
                  if (bedtimeField) root.commitTime("bedtime", bedtimeField.text)
                  if (wakeField) root.commitTime("wake", wakeField.text)
                  root.scheduleDraft = Model.copyPlanToDays(root.scheduleDraft, root.scheduleDay, ["mon", "tue", "wed", "thu", "fri"])
                  root.scheduleNonce = root.scheduleNonce + 1
                  root.scheduleSaved = false
                  Qt.callLater(root.fillScheduleFields)
                }
              }
              Button {
                text: "Weekend"
                onClicked: {
                  if (bedtimeField) root.commitTime("bedtime", bedtimeField.text)
                  if (wakeField) root.commitTime("wake", wakeField.text)
                  root.scheduleDraft = Model.copyPlanToDays(root.scheduleDraft, root.scheduleDay, ["sat", "sun"])
                  root.scheduleNonce = root.scheduleNonce + 1
                  root.scheduleSaved = false
                  Qt.callLater(root.fillScheduleFields)
                }
              }
              Button {
                text: "Copy to all days"
                onClicked: {
                  if (bedtimeField) root.commitTime("bedtime", bedtimeField.text)
                  if (wakeField) root.commitTime("wake", wakeField.text)
                  root.scheduleDraft = Model.copyPlanToDays(root.scheduleDraft, root.scheduleDay, Model.weekdayKeys())
                  root.scheduleNonce = root.scheduleNonce + 1
                  root.scheduleSaved = false
                  Qt.callLater(root.fillScheduleFields)
                }
              }
            }
            NumberField {
              width: parent.width
              label: "Daily cap (minutes, 0 = off)"
              from: 0
              to: 1440
              value: root.editPlan.cap_minutes || 0
              foreground: root.foreground
              fontFamily: root.fontFamily
              onModified: function(v) {
                root.updateEditPlan({ cap_minutes: v })
                root.scheduleSaved = false
              }
            }
            Text {
              text: "Bedtime (HH:MM)"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            TextField {
              id: bedtimeField
              width: parent.width
              placeholderText: "20:30"
              onActiveFocusChanged: root.editorFocused = activeFocus
              onEditingFinished: root.commitTime("bedtime", text)
            }
            Text {
              text: "Wake (HH:MM)"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            TextField {
              id: wakeField
              width: parent.width
              placeholderText: "07:00"
              onActiveFocusChanged: root.editorFocused = activeFocus
              onEditingFinished: root.commitTime("wake", text)
            }
            Text {
              text: "Windows"
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
            Repeater {
              model: root.editPlan.windows || []
              Row {
                width: parent.width
                spacing: Style.space(6)
                TextField {
                  width: Math.floor((parent.width - Style.space(60)) / 2)
                  text: modelData.start || ""
                  placeholderText: "07:00"
                  onActiveFocusChanged: root.editorFocused = activeFocus
                  onEditingFinished: root.commitWindow(index, text, undefined)
                }
                TextField {
                  width: Math.floor((parent.width - Style.space(60)) / 2)
                  text: modelData.end || ""
                  placeholderText: "20:30"
                  onActiveFocusChanged: root.editorFocused = activeFocus
                  onEditingFinished: root.commitWindow(index, undefined, text)
                }
                Button {
                  text: "×"
                  onClicked: {
                    root.scheduleDraft = Model.removeWindow(root.scheduleDraft, root.scheduleDay, index)
                    root.scheduleNonce = root.scheduleNonce + 1
                  }
                }
              }
            }
            Button {
              text: "Add window"
              onClicked: {
                root.scheduleDraft = Model.addWindow(root.scheduleDraft, root.scheduleDay)
                root.scheduleNonce = root.scheduleNonce + 1
              }
            }
            Button {
              text: "Save"
              onClicked: root.saveSchedule()
            }
            Text {
              visible: root.scheduleSaved
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Saved on this system. The child picks it up when online."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
            }
          }

          Text {
            visible: hearth.lastError.length > 0
            width: parent.width
            wrapMode: Text.WordWrap
            text: hearth.lastError
            color: root.urgent
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
          }
        }
      }

      Item {
        id: confirmFocus
        anchors.fill: parent
        visible: root.confirmOpen
        focus: root.confirmOpen
        Keys.onPressed: function(event) {
          if (confirmBox.handleKey(event)) event.accepted = true
        }

        ConfirmDialog {
          id: confirmBox
          anchors.fill: parent
          opened: root.confirmOpen
          message: root.confirmKind === "leave"
            ? "Ask a parent to release this system from the household?"
            : ("Remove " + (root.confirmLabel || "this system") + " from this household? They will be released.")
          confirmText: root.confirmKind === "leave" ? "Ask" : "Remove"
          cancelText: "Cancel"
          foreground: root.foreground
          fontFamily: root.fontFamily
          onCanceled: root.confirmOpen = false
          onConfirmed: {
            if (root.confirmKind === "leave") hearth.leave()
            else if (root.confirmId) hearth.forget(root.confirmId)
            root.confirmOpen = false
            root.screen = "home"
          }
        }
      }
    }
  }

  Timer {
    interval: 8000
    running: root.opened
    repeat: true
    onTriggered: root.phraseIndex = (root.phraseIndex + 1) % 5
  }
}
