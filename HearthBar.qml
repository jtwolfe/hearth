import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Ui

// Manifest bar-widget entry. Not named BarWidget.qml: a third-party plugin
// directory is an implicit QML import, and that filename collides with
// qs.Ui.BarWidget (Qt: "File name case mismatch").
BarWidget {
  id: root
  moduleName: "wolfe.hearth"

  readonly property var panel: panelLoader.item
  readonly property bool alert: !!(panel && panel.hearthService && panel.hearthService.alert)
  readonly property color iconColor: panel ? panel.barIconColor : (bar ? bar.foreground : Color.foreground)
  readonly property color emberColor: panel ? panel.urgent : (bar ? bar.urgent : Color.urgent)

  readonly property bool opened: panel ? panel.opened === true : false
  readonly property bool popoutSwitchClosing: panel ? panel.popoutSwitchClosing === true : false

  function injectPanel() {
    var target = panelLoader.item
    if (!target) return
    if ("bar" in target) target.bar = root.bar
    if ("settings" in target) target.settings = root.settings
    if ("anchorItem" in target) target.anchorItem = button
    if ("hostWidget" in target) target.hostWidget = root
  }

  function open() {
    if (panel) panel.open()
  }

  function close() {
    if (panel) panel.close()
  }

  function togglePanel() {
    if (panel) panel.toggle()
  }

  function closeForPopoutSwitch() {
    if (panel) panel.closeForPopoutSwitch()
  }

  function refresh() {
    if (panel) panel.refresh()
  }

  function applyLockHint(payloadJson) {
    if (panel) panel.applyLockFromIpc(payloadJson)
  }

  function pairFromIpc() {
    if (panel) panel.pairFromIpc()
  }

  function lockSelf() {
    if (panel) panel.lockSelf()
  }

  function unlockSelf() {
    if (panel) panel.unlockSelf()
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  onBarChanged: injectPanel()
  onSettingsChanged: injectPanel()

  Loader {
    id: panelLoader
    active: true
    source: Qt.resolvedUrl("Panel.qml")
    visible: false
    onLoaded: {
      root.injectPanel()
      Qt.callLater(root.injectPanel)
    }
  }

  LockOverlay {
    hearth: panel ? panel.hearthService : null
    anchorItem: button
  }

  IpcHandler {
    target: "wolfe.hearth"

    function open(): void { root.open() }
    function close(): void { root.close() }
    function show(): void { root.open() }
    function hide(): void { root.close() }
    function toggle(): void { root.togglePanel() }
    function refresh(): void { root.broadcast("refresh") }
    function pair(): void { root.pairFromIpc() }
    function applyLock(payloadJson: string): string {
      var items = root.bar && typeof root.bar.moduleWidgets === "function"
        ? root.bar.moduleWidgets(root.moduleName) : [root]
      for (var i = 0; i < items.length; i++) {
        if (items[i] && typeof items[i].applyLockHint === "function")
          items[i].applyLockHint(payloadJson)
      }
      return "ok"
    }
    function lock(): string {
      root.lockSelf()
      return "ok"
    }
    function unlock(): string {
      root.unlockSelf()
      return "ok"
    }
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
          color: root.iconColor
          ember: root.emberColor
          badge: root.alert
        }
      }
    }
    onPressed: function(buttonCode) {
      if (buttonCode === Qt.MiddleButton) root.refresh()
      else root.togglePanel()
    }
  }
}
