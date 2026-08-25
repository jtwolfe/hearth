import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Wayland
import qs.Commons
import qs.Ui
import "Model.js" as Model

// One overlay per bar-widget instance, on THIS instance's output only.
// Do not wrap in Variants { model: Quickshell.screens } — that is N×N on dual-head.
// Exclusive layer-shell does not eat Hyprland dispatcher binds (Super+Ctrl+L,
// Super+Return, Omarchy menu). Overlay cannot be dismissed with the login password.
// Card tokens match KeyboardPanel (Color.popups + Border.surfaceSpec).
PanelWindow {
  id: overlay

  property var hearth: null
  property var anchorItem: null

  readonly property var self: (hearth && hearth.status && hearth.status.self) ? hearth.status.self : {}
  readonly property bool isChild: {
    var role = (hearth && hearth.status) ? hearth.status.role : ""
    return role === "child" || self.role === "child"
  }
  readonly property bool paired: overlay.self && overlay.self.paired === true
  readonly property bool statusLocked: overlay.isChild && overlay.paired && overlay.self && overlay.self.locked === true
  readonly property bool showLock: overlay.statusLocked || (overlay.isChild && overlay.paired && !!(hearth && hearth.hintLocked))
  readonly property string reasonText: overlay.self.lock_reason || (hearth && hearth.hintReason) || "Locked by parent"
  readonly property string subtitleText: overlay.reasonText === "Time's up"
    ? Model.formatMinutes(Model.remaining(overlay.self)) + " remaining"
    : (overlay.self.wake ? "Wake " + overlay.self.wake : "Ask a parent to unlock")
  readonly property int bypassMinutes: Model.overrideMinutes(overlay.self)
  readonly property string unreadBody: Model.latestUnreadBody(hearth ? hearth.status : null, overlay.self.id)
  readonly property var anchorWindow: overlay.anchorItem && overlay.anchorItem.QsWindow ? overlay.anchorItem.QsWindow.window : null
  readonly property color fg: Color.popups.text
  readonly property color dim: Qt.darker(overlay.fg, 1.55)
  readonly property var cardBorder: Border.surfaceSpec("popups", "border", Color.popups.border, Math.max(1, Style.space(2)))

  screen: overlay.anchorWindow ? overlay.anchorWindow.screen : null
  visible: overlay.showLock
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
    color: Util.alpha(Color.background, 0.7)
    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.AllButtons
      onClicked: overlay.focusCard()
    }
  }

  BorderSurface {
    id: card
    anchors.centerIn: parent
    width: Math.min(parent.width - Style.space(48), Style.space(380))
    height: col.implicitHeight + card.contentTopInset + card.contentBottomInset
    color: Color.popups.background
    borderSpec: overlay.cardBorder
    padding: Style.spacing.popupPadding
    radius: Style.cornerRadius

    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.AllButtons
      onClicked: overlay.focusCard()
    }

    Column {
      id: col
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.top: parent.top
      anchors.leftMargin: card.contentLeftInset
      anchors.rightMargin: card.contentRightInset
      anchors.topMargin: card.contentTopInset
      spacing: Style.space(12)

      PanelHero {
        width: parent.width
        title: overlay.reasonText
        meta: overlay.subtitleText
        foreground: overlay.fg
        fontFamily: Style.font.family
        iconComponent: Component {
          HearthIcon {
            iconSize: Style.font.display
            color: overlay.fg
          }
        }
      }

      Text {
        visible: overlay.unreadBody.length > 0
        width: parent.width
        wrapMode: Text.WordWrap
        text: overlay.unreadBody
        color: overlay.fg
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
      }

      TextField {
        id: codeField
        width: parent.width
        placeholderText: "Override code"
        password: true
        foreground: overlay.fg
        onAccepted: overlay.redeem()
      }

      Button {
        width: parent.width
        text: "Unlock"
        foreground: overlay.fg
        onClicked: overlay.redeem()
      }

      Text {
        width: parent.width
        wrapMode: Text.WordWrap
        text: "bypasses lock for " + overlay.bypassMinutes + " minutes"
        color: overlay.dim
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
