import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Ui
import "Model.js" as Model

Panel {
  id: root
  moduleName: "wolfe.hearth"
  ipcTarget: "wolfe.hearth"
  manageIpc: false

  property string focusSection: "list"
  property int deviceIndex: 0
  property int phraseIndex: 0
  property bool cursorActive: false
  property string joinCode: ""
  property string screen: "home"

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
  readonly property string heroMeta: {
    if (!hearth.installed) return "hearthd is not running"
    if (isParent) return Model.heroPhrase(phraseIndex)
    if (self.paired) return Model.formatMinutes(Model.remaining(self)) + " left today"
    return "Not in a household"
  }

  Service { id: hearth }

  function close() { root.controller.hide() }

  // Bar.qml sizes the slot from this root's implicit size. Without these
  // the icon loads, IPC works, and the slot is 0×0 — nothing to see.
  implicitWidth: Math.max(button.implicitWidth, Style.bar.iconSlot)
  implicitHeight: Math.max(button.implicitHeight, Style.bar.sizeHorizontal)

  IpcHandler {
    target: "wolfe.hearth"
    function open() { root.open() }
    function close() { root.close() }
    function show() { root.open() }
    function hide() { root.close() }
    function toggle() { root.toggle() }
    function refresh() { hearth.refresh() }
    function pair() { hearth.pairCreate(); root.screen = "pair-host"; root.open() }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    tooltipText: "Hearth"
    iconComponent: Component {
      Item {
        HearthIcon {
          anchors.centerIn: parent
          iconSize: Style.space(11)
          color: root.barIconColor
          ember: root.urgent
          badge: hearth.alert
        }
      }
    }
    onPressed: function(buttonCode) {
      if (buttonCode === Qt.MiddleButton) hearth.refresh()
      else root.toggle()
    }
  }

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: panel.fittedContentWidth(Style.space(380))
    contentHeight: panel.fittedContentHeight(column.implicitHeight, Style.space(560))

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onMoveRequested: function(dx, dy) {
        if (!root.cursorActive) { root.cursorActive = true; return }
        if (dy !== 0 && kids.length) {
          root.deviceIndex = Math.max(0, Math.min(kids.length - 1, root.deviceIndex + dy))
        }
      }
      onActivateRequested: {}
      onCloseRequested: root.close()
      onTextKey: function(t) {
        if (t === "p" || t === "P") { hearth.pairCreate(); root.screen = "pair-host" }
        else if (t === "r" || t === "R") hearth.refresh()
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
            model: hearth.status.asks || []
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
                  text: (modelData.from_name || modelData.from) + " asked for " + modelData.minutes + " more minutes"
                  color: root.foreground
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.bodySmall
                  wrapMode: Text.WordWrap
                  width: parent.width
                }
                Row {
                  spacing: Style.space(8)
                  Button {
                    text: "Grant"
                    onClicked: hearth.grant(modelData.from, modelData.minutes)
                  }
                }
              }
            }
          }

          Repeater {
            model: root.screen === "home" && root.isParent ? root.kids : []
            delegate: Item {
              width: column.width
              implicitHeight: kidCol.implicitHeight + Style.space(8)
              Column {
                id: kidCol
                width: parent.width
                spacing: Style.space(4)
                RowLayout {
                  width: parent.width
                  Text {
                    text: modelData.name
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
                }
              }
            }
          }

          Button {
            visible: root.screen === "home" && root.isParent
            text: "Pair a system"
            onClicked: { hearth.pairCreate(); root.screen = "pair-host" }
          }

          Column {
            visible: root.screen === "home" && !root.isParent
            width: parent.width
            spacing: Style.space(8)
            Text {
              visible: !!self.paired
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Bedtime " + (self.bedtime || "off")
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Button {
              visible: !!self.paired
              text: "Ask for 30 more minutes"
              onClicked: hearth.askMore(30)
            }
            Button {
              visible: !self.paired
              text: "Join with a code"
              onClicked: root.screen = "pair-join"
            }
          }

          Column {
            visible: root.screen === "pair-host"
            width: parent.width
            spacing: Style.space(8)
            Text {
              width: parent.width
              wrapMode: Text.WordWrap
              text: "Show this code on the other system. Pair at home once; Iroh remembers the endpoint."
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
            }
            Text {
              text: (hearth.status.pairing && hearth.status.pairing.code) || "…"
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.heading
            }
            Button {
              visible: !!(hearth.status.pairing && hearth.status.pairing.guest_id)
              text: "Trust this system"
              onClicked: hearth.pairConfirm()
            }
            Button {
              text: "Cancel"
              onClicked: { hearth.pairCancel(); root.screen = "home" }
            }
          }

          Column {
            visible: root.screen === "pair-join"
            width: parent.width
            spacing: Style.space(8)
            TextField {
              id: codeField
              width: parent.width
              placeholderText: "K7M-P2Q"
              onTextChanged: root.joinCode = text
            }
            Button {
              text: "Join household"
              onClicked: hearth.pairJoin(root.joinCode)
            }
            Button {
              text: "Back"
              onClicked: root.screen = "home"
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
    }
  }

  Timer {
    interval: 8000
    running: root.opened
    repeat: true
    onTriggered: root.phraseIndex = (root.phraseIndex + 1) % 5
  }
}
