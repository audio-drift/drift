import QtQuick
import QtQuick.Controls
import QtQuick.Controls.Material
import QtQuick.Layouts

ApplicationWindow {
    id: win
    width: 720
    height: 560
    minimumWidth: 520
    minimumHeight: 500
    visible: true
    title: backend.current.title ? backend.current.title + " — Drift" : "Drift"
    color: "#0e0e10"

    Material.theme: Material.Dark
    Material.accent: theme.accent
    Material.roundedScale: theme.radius

    // A raised button without its shadow. Material draws the shadow with a shader in a layer
    // under the button, and the software renderer (main.cpp) draws no shaders, so the
    // button's whole background went with it.
    component SolidButton: Button {
        Component.onCompleted: background.layer.enabled = false
    }

    property bool helpVisible: false
    // Single-key shortcuts step aside while typing or picking a result.
    readonly property bool keys: !urlField.activeFocus && !resultsView.activeFocus
    readonly property bool searching: backend.results.length > 0 || backend.playlists.length > 0
    // A search finds songs and playlists, each under its own tab.
    readonly property bool showingPlaylists: resultsTabs.currentIndex === 1
    // The moods and genres take Up next's place, as search results do.
    property bool browsing: false

    function clock(seconds) {
        const s = Math.max(0, Math.floor(seconds))
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0")
    }

    function submit() {
        if (backend.isLink(urlField.text))
            content.forceActiveFocus()
        resultsTabs.currentIndex = 0
        backend.submit(urlField.text)
    }

    function browse(open) {
        win.browsing = open
        if (open) {
            backend.clearResults()
            backend.loadGenres()
        }
        content.forceActiveFocus()
    }

    function playGenre(index) {
        backend.playGenre(index)
        win.browse(false)
    }

    function playResult(index) {
        if (win.showingPlaylists)
            backend.playPlaylist(index)
        else
            backend.playSimilar(index)
        content.forceActiveFocus()
    }

    Connections {
        target: backend
        // Songs and playlists arrive one after the other; the second mustn't move the pick.
        function onResultsChanged() {
            if (!win.searching)
                return
            win.browsing = false
            if (!win.showingPlaylists && backend.results.length === 0)
                resultsTabs.currentIndex = 1
            if (!resultsView.activeFocus) {
                resultsView.currentIndex = 0
                resultsView.forceActiveFocus()
            }
        }
    }

    Shortcut { sequence: "?"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: win.helpVisible = !win.helpVisible }
    Shortcut { sequence: "Q"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: Qt.quit() }
    Shortcut { sequence: "Space"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.togglePause() }
    Shortcut { sequence: "N"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.next() }
    Shortcut { sequence: "P"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.previous() }
    Shortcut { sequence: "X"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.dislike() }
    Shortcut { sequence: "L"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.normalize = !backend.normalize }
    Shortcut { sequence: "Left"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.seek(-10) }
    Shortcut { sequence: "Right"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.seek(10) }
    Shortcut { sequence: "Up"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.changeVolume(5) }
    Shortcut { sequence: "Down"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: backend.changeVolume(-5) }
    Shortcut { sequence: "G"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: win.browse(!win.browsing) }
    Shortcut { sequence: "D"; enabled: win.keys; context: Qt.ApplicationShortcut; onActivated: discord.enabled = !discord.enabled }
    Shortcut { sequence: "Ctrl+L"; context: Qt.ApplicationShortcut; onActivated: { urlField.forceActiveFocus(); urlField.selectAll() } }
    Shortcut {
        sequence: "Escape"
        context: Qt.ApplicationShortcut
        onActivated: {
            if (win.helpVisible)
                win.helpVisible = false
            else if (win.browsing)
                win.browsing = false
            else if (win.searching && !urlField.activeFocus)
                backend.clearResults()
            content.forceActiveFocus()
        }
    }

    // Right-to-left languages mirror the window; the Translator sets the
    // application's layout direction.
    Item {
        id: content
        anchors.fill: parent
        focus: true
        LayoutMirroring.enabled: Qt.application.layoutDirection === Qt.RightToLeft
        LayoutMirroring.childrenInherit: true

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 24
            spacing: 16

            RowLayout {
                Layout.fillWidth: true
                spacing: 12

                TextField {
                    id: urlField
                    Layout.fillWidth: true
                    placeholderText: qsTr("Playlist link or song search")
                    selectByMouse: true
                    Component.onCompleted: text = backend.playlistUrl
                    onAccepted: win.submit()
                    Keys.onDownPressed: if (win.searching) resultsView.forceActiveFocus()
                }
                SolidButton {
                    text: backend.isLink(urlField.text) ? qsTr("Start radio") : qsTr("Search")
                    Material.background: theme.accent
                    Material.foreground: theme.accentForeground
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    enabled: urlField.text.trim().length > 0
                    onClicked: win.submit()
                }
                Button {
                    text: qsTr("Moods and genres")
                    // Always flat: a raised Material button is wider, and the field beside it would jump.
                    flat: true
                    highlighted: win.browsing
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    onClicked: win.browse(!win.browsing)
                }
            }

            Label {
                Layout.fillWidth: true
                visible: backend.error !== ""
                text: backend.error
                color: "#ff6b6b"
                wrapMode: Text.Wrap
            }

            RowLayout {
                Layout.fillWidth: true
                visible: updater.version !== ""
                spacing: 12

                Label {
                    Layout.fillWidth: true
                    text: (updater.ready ? qsTr("Drift %1 is ready to install") : qsTr("Drift %1 is out")).arg(updater.version)
                    opacity: 0.7
                    elide: Text.ElideRight
                }
                Button {
                    text: updater.ready ? qsTr("Restart and update") : qsTr("Download the update")
                    flat: true
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    onClicked: updater.install()
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 20

                // shortcut: the cover keeps square corners when Hyprland rounds windows; mask it if that matters.
                Rectangle {
                    Layout.preferredWidth: 132
                    Layout.preferredHeight: 132
                    color: "#1c1c20"
                    clip: true

                    Image {
                        anchors.fill: parent
                        source: backend.current.id ? "https://i.ytimg.com/vi/" + backend.current.id + "/mqdefault.jpg" : ""
                        sourceSize.width: 320
                        fillMode: Image.PreserveAspectCrop
                        asynchronous: true
                        cache: false
                    }

                    MouseArea {
                        anchors.fill: parent
                        enabled: backend.current.id !== undefined
                        cursorShape: Qt.PointingHandCursor
                        onClicked: backend.togglePause()
                    }
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 6

                    Label {
                        visible: backend.current.id !== undefined
                        text: backend.current.fromPlaylist ? (backend.genre || qsTr("From your playlist")) : qsTr("Radio")
                        color: theme.accent
                        font.pixelSize: 13
                    }
                    Label {
                        Layout.fillWidth: true
                        text: backend.current.title || qsTr("Paste a playlist link or search for a song")
                        font.pixelSize: 22
                        font.weight: Font.DemiBold
                        wrapMode: Text.Wrap
                        maximumLineCount: 2
                        elide: Text.ElideRight
                    }
                    Label {
                        Layout.fillWidth: true
                        visible: text !== ""
                        text: backend.current.artist || ""
                        opacity: 0.7
                        elide: Text.ElideRight
                    }
                    Label {
                        Layout.fillWidth: true
                        visible: text !== ""
                        text: backend.status
                        opacity: 0.5
                        elide: Text.ElideRight
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 12

                Label {
                    text: win.clock(slider.pressed ? slider.value : backend.position)
                    opacity: 0.7
                    font.features: { "tnum": 1 }
                }
                Slider {
                    id: slider
                    Layout.fillWidth: true
                    from: 0
                    to: Math.max(1, backend.duration)
                    enabled: backend.duration > 0
                    focusPolicy: Qt.NoFocus
                    onPressedChanged: if (!pressed) backend.seekTo(value)

                    Binding on value {
                        value: backend.position
                        when: !slider.pressed
                        restoreMode: Binding.RestoreNone
                    }
                }
                Label {
                    text: win.clock(backend.duration)
                    opacity: 0.7
                    font.features: { "tnum": 1 }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 12

                SolidButton {
                    Layout.preferredWidth: 120
                    text: backend.playing ? qsTr("Pause") : qsTr("Play")
                    Material.background: theme.accent
                    Material.foreground: theme.accentForeground
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    onClicked: backend.togglePause()
                }
                SolidButton {
                    text: qsTr("Next")
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    enabled: backend.current.id !== undefined
                    onClicked: backend.next()
                }
                Item { Layout.fillWidth: true }
                Label {
                    text: qsTr("Volume %1%").arg(backend.volume.toLocaleString(Qt.locale(), 'f', 0))
                    opacity: 0.6
                }
                Label {
                    text: qsTr("? for shortcuts")
                    opacity: 0.4
                }
            }

            RowLayout {
                visible: win.searching
                Layout.fillWidth: true
                spacing: 12

                TabBar {
                    id: resultsTabs
                    background: null

                    TabButton {
                        width: implicitWidth
                        text: qsTr("Songs")
                        focusPolicy: Qt.NoFocus
                    }
                    TabButton {
                        width: implicitWidth
                        text: qsTr("Playlists")
                        focusPolicy: Qt.NoFocus
                    }
                }
                Item { Layout.fillWidth: true }
                // The three playlists that match best, together, as one of the moods and genres.
                Button {
                    visible: win.showingPlaylists
                    text: qsTr("Radio from all of them")
                    flat: true
                    highlighted: true
                    focusPolicy: Qt.NoFocus
                    Material.roundedScale: theme.radius
                    onClicked: {
                        backend.playQuery(backend.query)
                        content.forceActiveFocus()
                    }
                }
            }

            Label {
                visible: win.searching
                Layout.fillWidth: true
                text: win.showingPlaylists ? qsTr("Pick a playlist: its songs take turns, each followed by a couple like it")
                                           : qsTr("Pick a song to play endless radio like it")
                font.pixelSize: 13
                opacity: 0.6
                elide: Text.ElideRight
            }

            ListView {
                id: resultsView
                visible: win.searching
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: win.showingPlaylists ? backend.playlists : backend.results
                boundsBehavior: Flickable.StopAtBounds
                highlightMoveDuration: 0
                highlight: Rectangle {
                    color: "#1c1c20"
                    radius: Math.min(4, theme.radius)
                }
                Keys.onReturnPressed: win.playResult(currentIndex)
                Keys.onEnterPressed: win.playResult(currentIndex)
                Keys.onUpPressed: currentIndex > 0 ? decrementCurrentIndex() : urlField.forceActiveFocus()
                Keys.onLeftPressed: resultsTabs.currentIndex = 0
                Keys.onRightPressed: resultsTabs.currentIndex = 1

                delegate: Item {
                    required property var modelData
                    required property int index
                    width: ListView.view.width
                    height: 40

                    MouseArea {
                        anchors.fill: parent
                        onClicked: win.playResult(index)
                    }

                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 8
                        anchors.rightMargin: 8
                        spacing: 12

                        Label {
                            Layout.fillWidth: true
                            // A song's artist, or a playlist's author and views.
                            readonly property string details: modelData.artist ?? modelData.details ?? ""
                            text: details ? modelData.title + "  ·  " + details : modelData.title
                            elide: Text.ElideRight
                        }
                        Label {
                            text: modelData.duration ? win.clock(modelData.duration) : ""
                            opacity: 0.5
                            font.features: { "tnum": 1 }
                        }
                    }
                }
            }

            ScrollView {
                id: genresView
                visible: win.browsing
                Layout.fillWidth: true
                Layout.fillHeight: true
                contentWidth: availableWidth
                clip: true

                ColumnLayout {
                    width: genresView.availableWidth
                    spacing: 8

                    Label {
                        visible: backend.loadingGenres
                        text: qsTr("Loading moods and genres…")
                        opacity: 0.5
                    }

                    Repeater {
                        model: backend.genres
                        delegate: ColumnLayout {
                            id: section
                            required property var modelData
                            Layout.fillWidth: true
                            Layout.bottomMargin: 8
                            spacing: 4

                            Label {
                                text: section.modelData.title
                                font.pixelSize: 13
                                opacity: 0.6
                            }
                            Flow {
                                Layout.fillWidth: true
                                spacing: 6

                                Repeater {
                                    model: section.modelData.genres
                                    delegate: SolidButton {
                                        required property var modelData
                                        // "R&B & soul": a button reads a lone & as a mnemonic.
                                        text: modelData.title.replace(/&/g, "&&")
                                        highlighted: modelData.title === backend.genre
                                        focusPolicy: Qt.NoFocus
                                        Material.roundedScale: theme.radius
                                        onClicked: win.playGenre(modelData.index)
                                    }
                                }
                            }
                        }
                    }

                    Label {
                        Layout.fillWidth: true
                        text: qsTr("Any other genre: search for it and open Playlists.")
                        wrapMode: Text.Wrap
                        font.pixelSize: 13
                        opacity: 0.5
                    }
                }
            }

            Label {
                visible: !win.searching && !win.browsing && backend.upcoming.length > 0
                text: qsTr("Up next")
                font.pixelSize: 13
                opacity: 0.6
            }

            ListView {
                visible: !win.searching && !win.browsing
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: backend.upcoming
                boundsBehavior: Flickable.StopAtBounds

                delegate: Item {
                    required property var modelData
                    required property int index
                    width: ListView.view.width
                    height: 36

                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: backend.playQueued(index)
                    }

                    RowLayout {
                        anchors.fill: parent
                        spacing: 12

                        Label {
                            Layout.fillWidth: true
                            text: modelData.title + "  ·  " + modelData.artist
                            elide: Text.ElideRight
                            opacity: 0.85
                        }
                        Label {
                            visible: modelData.fromPlaylist
                            text: backend.genre || qsTr("playlist")
                            color: theme.accent
                            font.pixelSize: 12
                        }
                        Label {
                            text: modelData.duration ? win.clock(modelData.duration) : ""
                            opacity: 0.5
                            font.features: { "tnum": 1 }
                        }
                    }
                }
            }
        }

        Rectangle {
            anchors.fill: parent
            visible: win.helpVisible
            color: "#d90e0e10"

            MouseArea {
                anchors.fill: parent
                onClicked: win.helpVisible = false
            }

            Rectangle {
                anchors.centerIn: parent
                width: help.implicitWidth + 48
                height: help.implicitHeight + 48
                radius: theme.radius
                color: "#1c1c20"

                ColumnLayout {
                    id: help
                    anchors.centerIn: parent
                    spacing: 10

                    Repeater {
                        model: [
                            ["Space", qsTr("Play or pause")],
                            ["N  P", qsTr("Next or previous track")],
                            ["X", qsTr("Never play this track again")],
                            ["← →", qsTr("Seek 10 seconds")],
                            ["↑ ↓", qsTr("Volume")],
                            ["L", backend.normalize ? qsTr("Stop leveling the loudness of tracks") : qsTr("Level the loudness of tracks")],
                            ["Ctrl+L", qsTr("Search or change playlist")],
                            ["G", qsTr("Moods and genres")],
                            ["Enter", qsTr("Search, or play the picked song")],
                            ["Esc", qsTr("Close search results")],
                            ["D", discord.enabled ? qsTr("Hide the track from Discord") : qsTr("Show the track in Discord")],
                            ["?", qsTr("Show shortcuts")],
                            ["Q", qsTr("Quit")]
                        ].concat(Qt.platform.os === "windows" ? [ // global hotkeys, see smtc.cpp
                            ["Alt+X", qsTr("Play or pause, from anywhere")],
                            ["Alt+C", qsTr("Next track, from anywhere")],
                            ["Alt+V  Alt+B", qsTr("Volume down or up, from anywhere")]
                        ] : [])
                        delegate: RowLayout {
                            required property var modelData
                            spacing: 24
                            Label {
                                Layout.preferredWidth: 72
                                text: modelData[0]
                                color: theme.accent
                                font.weight: Font.DemiBold
                            }
                            Label { text: modelData[1] }
                        }
                    }
                }
            }
        }
    }
}
