import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Wayland
import qs.Commons
import "Model.js" as Model

// One overlay per bar-widget instance, on THIS instance's output only.
// Do not wrap in Variants { model: Quickshell.screens } — that is N×N on dual-head.
// Exclusive layer-shell does not eat Hyprland dispatcher binds (Super+Ctrl+L,
// Super+Return, Omarchy menu). Overlay cannot be dismissed with the login password.
PanelWindow {
  id: overlay

  property var hearth: null
  property var anchorItem: null

  readonly property var self: (hearth && hearth.status && hearth.status.self) ? hearth.status.self : {}
  readonly property bool isChild: {
    var role = (hearth && hearth.status) ? hearth.status.role : ""
    return role === "child" || self.role === "child"
  }
  readonly property bool statusLocked: overlay.isChild && overlay.self && overlay.self.locked === true
  readonly property bool showLock: overlay.statusLocked || (overlay.isChild && !!(hearth && hearth.hintLocked))
  readonly property string reasonText: overlay.self.lock_reason || (hearth && hearth.hintReason) || "Locked by parent"
  readonly property int bypassMinutes: Model.overrideMinutes(overlay.self)
  readonly property string unreadBody: Model.latestUnreadBody(hearth ? hearth.status : null, overlay.self.id)
  readonly property var anchorWindow: overlay.anchorItem && overlay.anchorItem.QsWindow ? overlay.anchorItem.QsWindow.window : null

  screen: overlay.anchorWindow ? overlay.anchorWindow.screen : null
  visible: overlay.showLock
  focus: overlay.showLock
  color: "transparent"
  exclusionMode: ExclusionMode.Ignore
  WlrLayershell.namespace: "wolfe.hearth-lock"
  WlrLayershell.layer: WlrLayer.Overlay
  WlrLayershell.keyboardFocus: overlay.showLock ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

  anchors {
    top: true
    bottom: true
    left: true
    right: true
  }

  Rectangle {
    anchors.fill: parent
    color: Qt.rgba(0, 0, 0, 0.82)

    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.AllButtons
      onClicked: overlay.focusCard()
    }
  }

  Rectangle {
    id: card
    anchors.centerIn: parent
    width: Math.min(parent.width - Style.space(48), Style.space(420))
    implicitHeight: col.implicitHeight + Style.space(40)
    height: implicitHeight
    radius: Style.space(12)
    color: Color.background
    border.width: 1
    border.color: Qt.rgba(1, 1, 1, 0.12)

    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.AllButtons
      onClicked: overlay.focusCard()
    }

    Column {
      id: col
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.margins: Style.space(20)
      spacing: Style.space(12)

      Text {
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: overlay.reasonText
        color: Color.foreground
        font.family: Style.font.family
        font.pixelSize: Style.font.heading
      }

      Text {
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: overlay.reasonText === "Time's up"
          ? Model.formatMinutes(Model.remaining(overlay.self)) + " remaining"
          : (overlay.self.wake ? "Wake " + overlay.self.wake : "Ask a parent to unlock")
        color: Qt.darker(Color.foreground, 1.55)
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
      }

      Text {
        visible: overlay.unreadBody.length > 0
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: overlay.unreadBody
        color: Color.foreground
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
      }

      TextField {
        id: codeField
        width: parent.width
        placeholderText: "Override code"
        echoMode: TextInput.Password
        onAccepted: overlay.redeem()
      }

      Button {
        width: parent.width
        text: "Unlock"
        onClicked: overlay.redeem()
      }

      Text {
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: "bypasses lock for " + overlay.bypassMinutes + " minutes"
        color: Qt.darker(Color.foreground, 1.55)
        font.family: Style.font.family
        font.pixelSize: Style.font.caption
      }
    }
  }

  Keys.onPressed: function(event) {
    if (codeField.activeFocus) return
    event.accepted = true
  }

  function focusCard() {
    codeField.forceActiveFocus()
  }

  function redeem() {
    var c = codeField.text
    if (!c || !hearth) return
    hearth.overrideRedeem(c)
    codeField.text = ""
  }

  onShowLockChanged: {
    if (overlay.showLock) Qt.callLater(overlay.focusCard)
    else codeField.text = ""
  }
}
