package dev.spotless.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import kotlinx.coroutines.delay
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import kotlinx.coroutines.launch
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.first
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import dev.spotless.Core
import dev.spotless.core.Action
import dev.spotless.core.Header
import dev.spotless.core.ListenBrainz
import dev.spotless.core.Lovable
import dev.spotless.core.Played
import dev.spotless.core.Song
import dev.spotless.core.SortOrder
import dev.spotless.core.SpotifyRow
import dev.spotless.core.SpotifyView
import dev.spotless.core.Tab
import dev.spotless.core.TabSync
import dev.spotless.core.Everywhere
import dev.spotless.core.Track
import dev.spotless.core.Session
import kotlin.math.abs
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Spacer
import androidx.compose.runtime.produceState
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.Path
import dev.spotless.core.Status
import kotlin.math.sin

private val ROW = 52.dp
private val HEADER = 30.dp
/** The empty header that ends a run, before songs under none. */
private val RUN_END = 12.dp
/** How far songs under a header sit in. */
private val UNDER_INDENT = 10.dp

/**
 * The main screen: the playlist tabs, the viewed playlist, and the player.
 * Holding a song selects it, for Q NEXT, copying, removing and moving;
 * holding another then selects every song from the last one picked up to
 * it. While COPY or MOVE is on, the tabs are where the songs go: tapping
 * one sends them there. Two or more songs in a row added from one place, or gathered by the
 * last sort, sit under a header with its name; an empty header ends the
 * run before songs under none. SORT and HEADERS are in the tab editor.
 *
 * FIND, beside CLEAR, narrows the songs to those with every word typed in
 * their name, artists' or album's, as it's typed; ✕ or Back shows them all
 * again. Narrowed, songs can't be dragged to another place, and holding a
 * tab for its editor (SORT) closes the find.
 *
 * The Spotify tab, while Spotless is in Spotify Connect, shows the
 * account's queue instead: what played, the song playing, then what comes.
 */
@Composable
fun PlaylistsScreen(core: Core, openSettings: () -> Unit) {
    val queue = viewedQueue(core)
    // Entries of the viewed playlist; ones since removed drop out.
    var picked by remember(core.tabs.viewed) { mutableStateOf(emptySet<ULong>()) }
    val entries = if (queue != null) queueSongs(queue).map { it.entry } else core.playlist?.songs?.map { it.entry }.orEmpty()
    val selected = entries.filter { it in picked }
    val selecting = selected.isNotEmpty()
    var sending by remember(core.tabs.viewed) { mutableStateOf<Send?>(null) }
    // COPY's SPOTIFY…: the picker in place of the tabs to copy to.
    var toSpotify by remember(core.tabs.viewed) { mutableStateOf(false) }
    var editing by remember { mutableStateOf<ULong?>(null) }
    var adding by remember { mutableStateOf(false) }
    val done = {
        picked = emptySet()
        sending = null
        toSpotify = false
    }
    // COPY's or MOVE's choice of tab, made on the tabs themselves. Someone
    // else's playlist's songs are copied, never moved out.
    val movable = selecting && (queue == null || movable(queue, selected)) && !readOnly(core)
    val targeting = sending?.takeIf { selecting && !toSpotify && (it == Send.COPY || movable) }
    // Back ends a selection first, then closes the find.
    BackHandler(enabled = core.finding != null && !selecting) { core.find(null) }
    BackHandler(enabled = selecting) { done() }
    BackHandler(enabled = editing != null) { editing = null }
    BackHandler(enabled = adding) { adding = false }
    Column(Modifier.fillMaxSize().background(Classic.frame).safeDrawingPadding()) {
        if (selecting) {
            SelectBar(core, queue, selected, { picked = entries.toSet() }, sending, movable, { sending = it.takeIf { it != sending } }, done)
            val tracks = selectedTracks(core, queue, selected)
            if (toSpotify) {
                val name = core.tabs.tabs.firstOrNull { it.id == core.tabs.viewed }?.name.orEmpty()
                SpotifyPicker(core, tracks, name, close = { toSpotify = false }, done = done)
            } else {
                targeting?.let { SendBar(core, it, selected, tracks, { toSpotify = true }, done) }
            }
        } else {
            TopBar(core, openSettings)
        }
        val naming = remember(editing) {
            editing?.let { id -> core.tabs.tabs.firstOrNull { it.id == id && !it.spotify }?.let { NameEdit(id, it.name) } }
        }
        // A tab held is shown too: the one pressed in is the one edited.
        val target = targeting?.let { send ->
            val tracks = selectedTracks(core, queue, selected)
            val from = core.tabs.viewed
            TabTarget(send, { tab -> tab.id != from && !tab.readOnly && (!tab.spotify || core.spotify?.takesSongs == true) }) { id ->
                core.apply(if (send == Send.COPY) Action.CopyTo(id, tracks) else Action.MoveTo(from, id, selected))
                done()
            }
        }
        Tabs(core, naming, target, {
            editing = it
            core.find(null)
            core.apply(Action.SelectPlaylist(it))
        }, { adding = !adding }, { if (it != editing) editing = null })
        // The editor unrolls from the tabs, and rolls back up; the last one
        // stays drawn while it does.
        var edited by remember { mutableStateOf<Pair<ULong, NameEdit?>?>(null) }
        editing?.let { edited = it to naming }
        AnimatedVisibility(editing != null, enter = expandVertically(expandFrom = Alignment.Top) + fadeIn(), exit = shrinkVertically(shrinkTowards = Alignment.Top) + fadeOut()) {
            edited?.let { (id, name) -> TabEditor(core, id, name) { if (editing == id) editing = null } }
        }
        if (adding && core.settings.spotifyTabClosed) AddBar(core) { adding = false }
        // Not under the tab editor, which it would pass for part of.
        AnimatedVisibility(editing == null, enter = expandVertically() + fadeIn(), exit = shrinkVertically() + fadeOut()) {
            if (core.finding != null && queue == null && !selecting) FindRow(core) else Summary(core, queue, selected, targeting)
        }
        ErrorNote(core)
        if (queue != null) {
            QueueSongs(core, queue, selected, { picked = it }, Modifier.weight(1f))
        } else {
            Songs(core, selected, { picked = it }, Modifier.weight(1f))
        }
        if (core.signedOut && !selecting) SignInLine(core)
        // The equaliser unrolls between the songs and the display (EQ).
        AnimatedVisibility(core.settings.equaliserShown && !selecting, enter = expandVertically() + fadeIn(), exit = shrinkVertically() + fadeOut()) {
            EqualiserPanel(core)
        }
        if (selecting) {
            Box(Modifier.padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 14.dp)) { MiniPlayer(core) }
        } else {
            PlayerPanel(core, openSettings)
        }
    }
}

/** Signed out: Spotify's songs are dim, and this says so, with SIGN IN. */
@Composable
private fun SignInLine(core: Core) {
    val (status, button) = when (core.session) {
        Session.SigningIn -> "WAITING FOR YOUR BROWSER" to "OPEN AGAIN"
        is Session.Failed -> "COULDN'T SIGN IN" to "SIGN IN AGAIN"
        else -> "NOT SIGNED IN TO SPOTIFY" to "SIGN IN"
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicText(status, Modifier.weight(1f), style = label(12.sp, Classic.dim))
        TextButton(button, { core.apply(Action.SignIn) }, Modifier.height(40.dp))
    }
}

@Composable
private fun TopBar(core: Core, openSettings: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(56.dp).padding(start = 16.dp, end = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Logo(Modifier.weight(1f).padding(end = 4.dp))
        GlyphButton(Glyph.Search, "Browse", { core.apply(Action.OpenBrowse) }, Modifier.width(48.dp))
        GlyphButton(Glyph.Menu, "Settings", openSettings, Modifier.width(48.dp))
    }
}

/** The tab viewed is someone else's playlist: its songs can't change. */
private fun readOnly(core: Core) = core.tabs.tabs.any { it.id == core.tabs.viewed && it.readOnly }

/** The Spotify tab's queue, when that is the tab viewed. */
private fun viewedQueue(core: Core): SpotifyView? =
    core.spotify?.takeIf { core.tabs.tabs.any { it.id == core.tabs.viewed && it.spotify } }

/** The queue's songs, without the headings between them. */
private fun queueSongs(queue: SpotifyView) = queue.rows.filterIsInstance<SpotifyRow.Song>()

/** The selected songs' tracks, in the tab's order. */
private fun selectedTracks(core: Core, queue: SpotifyView?, selected: List<ULong>): List<Track> =
    if (queue != null) {
        queueSongs(queue).filter { it.entry in selected }.map { it.track }
    } else {
        core.playlist?.songs?.filter { it.entry in selected }?.map { it.track }.orEmpty()
    }

/**
 * Of the queue, only songs to come can move to a playlist, and only while
 * it takes changes: Spotless has it, or no device does.
 */
private fun movable(queue: SpotifyView, selected: List<ULong>) =
    queue.takesSongs && queueSongs(queue).filter { it.entry in selected }.all { it.played == Played.NEXT }

/** What COPY and MOVE do with the selected songs. */
private enum class Send { COPY, MOVE }

/** In place of the top bar while songs are selected. */
@Composable
private fun SelectBar(
    core: Core,
    queue: SpotifyView?,
    selected: List<ULong>,
    all: () -> Unit,
    sending: Send?,
    movable: Boolean,
    send: (Send) -> Unit,
    done: () -> Unit,
) {
    val id = core.tabs.viewed
    val count = if (queue != null) queueSongs(queue).size else core.playlist?.songs?.size ?: return
    // Of the queue, only songs to come can go, and only while Spotless has it.
    val removable = if (queue == null) {
        selected.takeUnless { readOnly(core) }.orEmpty()
    } else if (queue.heldHere) {
        queueSongs(queue).filter { it.entry in selected && it.played == Played.NEXT }.map { it.entry }
    } else {
        emptyList()
    }
    Row(
        Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GlyphButton(Glyph.Close, "Stop selecting", done, Modifier.width(48.dp))
        // How many are selected shows below the tabs: the buttons need the room.
        Box(Modifier.weight(1f))
        TextButton("ALL", all, enabled = selected.size < count)
        if (queue == null) TextButton("Q NEXT", { core.apply(Action.ToggleMarks(selected)) })
        TextButton("COPY", { send(Send.COPY) }, on = sending == Send.COPY)
        TextButton("MOVE", { send(Send.MOVE) }, on = sending == Send.MOVE && movable, enabled = movable)
        GlyphButton(Glyph.Trash, if (queue != null) "Remove from the queue" else "Remove from the playlist", {
            core.apply(Action.Remove(id, removable))
            done()
        }, Modifier.width(48.dp), enabled = removable.isNotEmpty())
    }
}

/**
 * While ListenBrainz is connected, LOVE beside the count of songs selected
 * (the selection bar has no room): UNLOVE while they're all loved there.
 */
@Composable
private fun Love(core: Core, queue: SpotifyView?, selected: List<ULong>) {
    val songs = if (queue != null) {
        queueSongs(queue).filter { it.entry in selected }.map { it.track to it.loved }
    } else {
        core.playlist?.songs?.filter { it.entry in selected }?.map { it.track to it.loved }.orEmpty()
    }
    val all = songs.all { it.second }
    ChromeButton({
        // Those not so already; the core loves each once, however often it's in the tab.
        val lovable = songs
            .filter { it.second == all }
            .map { (track, _) -> Lovable(track.uri, track.artists.firstOrNull()?.name.orEmpty(), track.title, track.album.name) }
        core.apply(Action.SetLoved(lovable, !all))
    }, Modifier.height(32.dp), description = if (all) "Unlove on ListenBrainz" else "Love on ListenBrainz") {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(12.dp).drawBehind { glyph(if (all) Glyph.Unloved else Glyph.Heart, Classic.chrome) })
            BasicText(if (all) "UNLOVE" else "LOVE", style = label(11.sp, Classic.chrome))
        }
    }
}

/**
 * COPY's and MOVE's places other than a tab (the tabs below are the rest):
 * a new playlist, which shows; and for a copy, Spotify or another app.
 */
@Composable
private fun SendBar(core: Core, send: Send, selected: List<ULong>, tracks: List<Track>, toSpotify: () -> Unit, done: () -> Unit) {
    val from = core.tabs.viewed
    Row(
        Modifier.fillMaxWidth().padding(8.dp).background(Classic.frame).bevel().padding(8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicText(if (send == Send.COPY) "COPY TO" else "MOVE TO", style = label(12.sp, Classic.label, 0.06.em))
        LazyRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            // First, where it can always be seen.
            item(key = "new") {
                TextButton("+ NEW", {
                    core.apply(Action.NewPlaylistWith(tracks))
                    if (send == Send.MOVE) core.apply(Action.Remove(from, selected))
                    done()
                }, Modifier.height(44.dp))
            }
            // A copy only: songs on Spotify stay in the tab too.
            if (send == Send.COPY) {
                item(key = "spotify") { TextButton("SPOTIFY…", toSpotify, Modifier.height(44.dp)) }
                // Their links, to another app.
                item(key = "share") {
                    TextButton("SHARE…", {
                        core.share(tracks.map { it.uri })
                        done()
                    }, Modifier.height(44.dp))
                }
            }
        }
    }
}

/**
 * The tabs as COPY's or MOVE's targets: those [takes] lit and outlined,
 * the one viewed and Spotify's while it takes no songs greyed.
 */
private class TabTarget(val send: Send, val takes: (Tab) -> Boolean, val pick: (ULong) -> Unit)

/** A tab being dragged: where it was, its tab's left edges then, and how far it has moved. */
private class TabDrag(val id: ULong, val from: Int, val lefts: List<Float>, val widths: List<Float>) {
    var dx by mutableFloatStateOf(0f)

    /** Where it would go: past a tab once its edge reaches that tab's middle. */
    fun target(): Int {
        val left = lefts[from] + dx
        val right = left + widths[from]
        val middle = { i: Int -> lefts[i] + widths[i] / 2 }
        val after = (from + 1 until lefts.size).count { right > middle(it) }
        val before = (0 until from).count { left < middle(it) }
        return from + after - before
    }
}

/**
 * The playlists' tabs. Holding one or swiping down from it opens its
 * editor, its name typed in the tab itself; holding it and sliding moves
 * it, the others making room. As a [target], tapping one only sends the
 * songs selected there, and it can't be held, swiped or added to.
 */
@Composable
private fun Tabs(core: Core, naming: NameEdit?, target: TabTarget?, edit: (ULong) -> Unit, add: () -> Unit, tapped: (ULong?) -> Unit) {
    val tabs = core.tabs.tabs
    val state = rememberLazyListState()
    var drag by remember { mutableStateOf<TabDrag?>(null) }
    val gap = with(LocalDensity.current) { 4.dp.toPx() }
    // How far down a swipe on a tab opens its editor.
    val pull = with(LocalDensity.current) { 24.dp.toPx() }
    val haptics = LocalHapticFeedback.current
    // The viewed tab in sight, or the one held: there already on opening,
    // glided to after.
    val viewed = tabs.indexOfFirst { it.id == (naming?.id ?: core.tabs.viewed) }
    var opened by remember { mutableStateOf(false) }
    LaunchedEffect(viewed) {
        if (viewed < 0) return@LaunchedEffect
        // Laid out first, so a tab already in sight stays put.
        snapshotFlow { state.layoutInfo.totalItemsCount }.first { it > 0 }
        val info = state.layoutInfo
        val item = info.visibleItemsInfo.firstOrNull { it.index == viewed }
        val seen = item != null && item.offset >= info.viewportStartOffset && item.offset + item.size <= info.viewportEndOffset
        if (!seen) if (opened) state.animateScrollToItem(viewed) else state.scrollToItem(viewed)
        opened = true
    }
    LazyRow(
        Modifier.fillMaxWidth().height(44.dp),
        state = state,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        contentPadding = PaddingValues(horizontal = 8.dp),
    ) {
        itemsIndexed(tabs, key = { _, tab -> tab.id.toLong() }) { index, tab ->
            val takes = target?.takes?.invoke(tab)
            val on = tab.id == core.tabs.viewed && target == null
            val held = drag?.takeIf { it.id == tab.id }
            // The others slide aside to make room.
            val room = drag?.let { d ->
                val to = d.target()
                val width = d.widths[d.from] + gap
                when {
                    d.id == tab.id -> 0f
                    index in (d.from + 1)..to -> -width
                    index in to until d.from -> width
                    else -> 0f
                }
            } ?: 0f
            val slide by animateFloatAsState(
                room,
                if (drag != null) tween(120) else snap(),
                label = "tab",
            )
            val outline = with(LocalDensity.current) { 1.dp.toPx() }
            ChromeButton(
                {
                    if (target != null) {
                        target.pick(tab.id)
                    } else {
                        // Another tab than the one held: its editor closes.
                        tapped(tab.id)
                        core.apply(Action.SelectPlaylist(tab.id))
                    }
                },
                Modifier
                    .fillMaxHeight()
                    .zIndex(if (held != null) 1f else 0f)
                    .graphicsLayer { translationX = held?.dx ?: slide }
                    // A target's outline, inside the bevel.
                    .then(
                        if (takes == true) {
                            Modifier.drawWithContent {
                                drawContent()
                                val inset = 3 * outline
                                drawRect(
                                    Classic.lcd,
                                    topLeft = Offset(inset, inset),
                                    size = Size(size.width - 2 * inset, size.height - 2 * inset),
                                    style = Stroke(outline),
                                )
                            }
                        } else {
                            Modifier
                        },
                    )
                    // A swipe down opens its editor too, as holding it does.
                    .pointerInput(tab.id, target != null) {
                        if (target != null) return@pointerInput
                        var pulled = 0f
                        detectVerticalDragGestures(
                            onDragStart = { pulled = 0f },
                            onVerticalDrag = { change, amount ->
                                change.consume()
                                val was = pulled
                                pulled += amount
                                if (was < pull && pulled >= pull) {
                                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                    edit(tab.id)
                                }
                            },
                        )
                    }
                    .pointerInput(tab.id, index, tabs.size, target != null) {
                        if (target != null) return@pointerInput
                        detectDragGesturesAfterLongPress(
                            onDragStart = {
                                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                val items = state.layoutInfo.visibleItemsInfo
                                    .filter { it.index < tabs.size }
                                    .sortedBy { it.index }
                                // Every tab is laid out when they fit; a strip
                                // longer than the screen moves what it shows.
                                if (items.size == tabs.size) {
                                    drag = TabDrag(
                                        tab.id,
                                        index,
                                        items.map { it.offset.toFloat() },
                                        items.map { it.size.toFloat() },
                                    )
                                }
                            },
                            onDrag = { change, amount ->
                                change.consume()
                                drag?.let { d ->
                                    val left = d.lefts[d.from]
                                    val end = d.lefts.last() + d.widths.last() - d.widths[d.from]
                                    d.dx = (d.dx + amount.x).coerceIn(d.lefts.first() - left, end - left)
                                }
                            },
                            onDragEnd = {
                                val d = drag
                                drag = null
                                when {
                                    d == null -> edit(tab.id)
                                    abs(d.dx) < 8f -> edit(tab.id)
                                    d.target() != d.from -> core.apply(Action.MovePlaylist(tab.id, d.target().toUInt()))
                                }
                            },
                            onDragCancel = { drag = null },
                        )
                    },
                on = on,
                enabled = takes != false,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    // The playing tab's mark: bars while a song plays, ▶ paused.
                    if (tab.id == core.player.playlist) {
                        if (core.player.status == Status.PLAYING) DancingBars() else PlayMark()
                        Spacer(Modifier.width(6.dp))
                    }
                    // Someone else's playlist keeps its name.
                    if (naming?.id == tab.id && !tab.readOnly) {
                        NameField(core, naming)
                    } else {
                        val color = when (takes) {
                            true -> Classic.lcd
                            false -> Classic.label
                            null -> if (on) Classic.lcd else Classic.chrome
                        }
                        BasicText(tab.name, style = body(14.sp, color))
                    }
                    // One on Spotify's mark, lit while it's the same as there.
                    tab.sync?.let { sync ->
                        val color = when (sync) {
                            TabSync.UpToDate -> if (on) Classic.lcd else Classic.chrome
                            TabSync.Waiting -> Classic.label
                            is TabSync.Failed -> Classic.warning
                        }
                        Spacer(Modifier.width(6.dp))
                        Box(Modifier.size(14.dp).drawBehind { glyph(if (tab.readOnly) Glyph.CloudOutline else Glyph.Cloud, color) })
                        // ⇅ on all the account's devices, dim while that's being done.
                        tab.everywhere?.let { everywhere ->
                            Spacer(Modifier.width(3.dp))
                            val dim = everywhere == Everywhere.MAKING
                            Box(Modifier.size(14.dp).drawBehind { glyph(Glyph.Sync, if (dim) Classic.label else color) })
                        }
                    }
                }
            }
        }
        // A new playlist to send to is the bar's + NEW.
        if (target == null) item {
            // With the Spotify tab closed, + opens it too.
            val closed = core.settings.spotifyTabClosed
            ChromeButton(
                {
                    tapped(null)
                    if (closed) add() else core.apply(Action.NewPlaylist)
                },
                Modifier.fillMaxHeight(),
                description = if (closed) "New playlist or the Spotify tab" else "New playlist",
            ) {
                BasicText("+", style = label(20.sp))
            }
        }
    }
}

/** Three bars bouncing like a level meter, as the desktop's playing tab has. */
@Composable
private fun DancingBars() {
    val time by produceState(0f) {
        val start = withFrameMillis { it }
        while (true) withFrameMillis { value = (it - start) / 1000f }
    }
    Canvas(Modifier.size(9.dp, 10.dp)) {
        val unit = size.width / 9f
        listOf(7f to 0f, 9.5f to 1.3f, 6f to 2.4f).forEachIndexed { n, (speed, phase) ->
            val height = size.height * (2f + 7f * abs(sin(time * speed + phase))) / 9f
            drawRect(
                Classic.lcd,
                topLeft = Offset(n * 3.5f * unit, size.height - height),
                size = Size(2.5f * unit, height),
            )
        }
    }
}

/** The playing tab's mark while its song is paused. */
@Composable
private fun PlayMark() {
    Canvas(Modifier.size(9.dp, 10.dp)) {
        drawPath(
            Path().apply {
                moveTo(size.width * 0.15f, 0f)
                lineTo(size.width * 0.95f, size.height / 2)
                lineTo(size.width * 0.15f, size.height)
                close()
            },
            Classic.lcd,
        )
    }
}

/** What + offers while the Spotify tab is closed. */
@Composable
private fun AddBar(core: Core, done: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(8.dp).background(Classic.frame).bevel().padding(8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TextButton("NEW PLAYLIST", {
            core.apply(Action.NewPlaylist)
            done()
        })
        TextButton("SPOTIFY", {
            core.apply(Action.OpenSpotifyTab)
            done()
        })
        Box(Modifier.weight(1f))
        GlyphButton(Glyph.Close, "Done", done, Modifier.width(48.dp))
    }
}

/**
 * A panel that a swipe up closes: it follows the finger and fades, and
 * springs back if let go short of that. Screen readers offer Close.
 */
@Composable
private fun Modifier.swipesUp(close: () -> Unit): Modifier {
    val offset = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    val far = with(LocalDensity.current) { 48.dp.toPx() }
    return semantics { customActions = listOf(CustomAccessibilityAction("Close") { close(); true }) }.graphicsLayer {
        translationY = offset.value
        alpha = 1f - (-offset.value / (3 * far)).coerceIn(0f, 0.7f)
    }.pointerInput(close) {
        detectVerticalDragGestures(
            onVerticalDrag = { change, amount ->
                change.consume()
                scope.launch { offset.snapTo((offset.value + amount).coerceAtMost(0f)) }
            },
            onDragEnd = { if (offset.value < -far) close() else scope.launch { offset.animateTo(0f) } },
            onDragCancel = { scope.launch { offset.animateTo(0f) } },
        )
    }
}

/** The bar centred on a swipeable panel's bottom edge, where it's pushed up. */
private fun Modifier.grabHandle() = drawWithContent {
    drawContent()
    val width = 36.dp.toPx()
    val height = 4.dp.toPx()
    drawRoundRect(
        Classic.label,
        Offset((size.width - width) / 2, size.height - 6.dp.toPx() - height),
        Size(width, height),
        CornerRadius(height / 2),
    )
}

/** The held tab's name as typed: in the tab, kept by the editor. */
private class NameEdit(val id: ULong, name: String) {
    var name by mutableStateOf(name)
    val field = FocusRequester()

    /** The name typed, kept; left empty, it's the old name again. */
    fun keep(core: Core) {
        val now = core.tabs.tabs.firstOrNull { it.id == id }?.name ?: return
        if (name.isBlank()) {
            name = now
        } else if (name.trim() != now) {
            core.apply(Action.RenamePlaylist(id, name.trim()))
        }
    }
}

/** The held tab's name, typed in place; the keyboard comes on a tap. */
@Composable
private fun NameField(core: Core, naming: NameEdit) {
    val focus = LocalFocusManager.current
    BasicTextField(
        naming.name,
        { naming.name = it },
        Modifier
            .widthIn(min = 32.dp, max = 220.dp)
            .focusRequester(naming.field)
            // Underlined: it can be typed in.
            .drawBehind {
                drawLine(Classic.lcd, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
            }
            .semantics { contentDescription = "Playlist name" },
        textStyle = body(14.sp, Classic.lcd),
        singleLine = true,
        cursorBrush = SolidColor(Classic.lcd),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = {
            naming.keep(core)
            focus.clearFocus()
        }),
    )
}

/**
 * A held tab's sorting, duplicating, sharing one on Spotify and headers;
 * putting it on Spotify or on all devices; then, under a line, removing it
 * from Spotify or unfollowing, and closing or deleting it; ? for what they
 * do. Its name is typed in the tab.
 */
@Composable
private fun TabEditor(core: Core, id: ULong, naming: NameEdit?, done: () -> Unit) {
    val tabs = core.tabs.tabs
    val at = tabs.indexOfFirst { it.id == id }
    if (at < 0) {
        // Deleted meanwhile.
        LaunchedEffect(id) { done() }
        return
    }
    val tab = tabs[at]
    if (tab.spotify || naming == null) return SpotifyTabEditor(core, id, at, done)
    // Deleting, and removing from Spotify, ask once more on the same button.
    var deleting by remember(id) { mutableStateOf(false) }
    var removing by remember(id) { mutableStateOf(false) }
    var help by remember(id) { mutableStateOf(false) }
    var sorting by remember(id) { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    // The name typed is kept before whatever is tapped next.
    val keep = {
        naming.keep(core)
        focus.clearFocus()
    }
    // Closed some other way, or another tab held: still kept.
    DisposableEffect(id) { onDispose { keep() } }
    val onSpotify = tab.sync != null
    val signedIn = core.session is Session.Ready
    Column(
        Modifier.swipesUp(done).fillMaxWidth().padding(8.dp).background(Classic.frame).bevel().grabHandle()
            .padding(start = 8.dp, top = 8.dp, end = 8.dp, bottom = 18.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (help) {
            TabHelp {
                help = false
            }
            return@Column
        }
        if (sorting) {
            SortChoices(
                sort = {
                    core.apply(Action.Reorder(id, it))
                    done()
                },
                cancel = { sorting = false },
            )
            return@Column
        }
        // What's done with it most: icons where there's one people know.
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            GlyphButton(Glyph.Sort, "Sort", {
                keep()
                sorting = true
            }, Modifier.width(48.dp), enabled = tab.songs > 1u && !tab.readOnly)
            // A new local tab with its songs, "Name (copy)".
            GlyphButton(Glyph.Duplicate, "Duplicate", {
                keep()
                core.apply(Action.DuplicatePlaylist(id))
                done()
            }, Modifier.width(48.dp))
            // Its playlist's link, to another app, as YOUR SPOTIFY's.
            tab.link?.let { link ->
                GlyphButton(Glyph.Share, "Share the playlist", {
                    keep()
                    core.share(listOf(link))
                }, Modifier.width(48.dp))
            }
            // Lit while on, as the desktop's.
            val headers = core.playlist?.takeIf { it.id == id }?.headersOn ?: true
            TextButton("HEADERS", {
                keep()
                core.apply(Action.SetHeaders(id, !headers))
            }, on = headers)
            Box(Modifier.weight(1f))
            TextButton("?", {
                keep()
                help = true
            }, Modifier.width(48.dp))
        }
        // Where it's kept. Someone else's has no say in that.
        if (!tab.readOnly) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (onSpotify) {
                    // Lit while on, as HEADERS; taking it off loses nothing:
                    // no second ask.
                    val on = tab.everywhere != null
                    TextButton("ON ALL MY DEVICES", {
                        keep()
                        core.apply(Action.SetEverywhere(id, !on))
                    }, enabled = signedIn && tab.made, on = on)
                } else {
                    // A new playlist of the account's, kept the same as the tab.
                    TextButton("PUT ON SPOTIFY", {
                        keep()
                        core.apply(Action.PutOnSpotify(id))
                        done()
                    }, enabled = signedIn && tab.notFromSpotify == 0u)
                }
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Classic.button))
        // Taking it away, bottom right: × closes one on Spotify (it stays
        // there, and YOUR SPOTIFY in Browse opens it again), the bin deletes
        // a local one. The last one leaves an empty Default.
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (tab.readOnly) {
                // Out of the account's playlists, at once: the tab stays,
                // local, with UNDO beside the message saying so.
                TextButton("UNFOLLOW", {
                    keep()
                    core.apply(Action.RemoveTabFromSpotify(id))
                    done()
                }, enabled = signedIn && tab.made)
            } else if (onSpotify) {
                // Deletes its playlist on Spotify; the tab stays, local, with
                // UNDO beside the message saying so.
                TextButton(if (removing) "REMOVE FROM SPOTIFY?" else "REMOVE FROM SPOTIFY", {
                    keep()
                    if (removing) {
                        core.apply(Action.RemoveTabFromSpotify(id))
                        done()
                    } else {
                        removing = true
                    }
                }, enabled = signedIn && tab.made, lit = removing)
            }
            Box(Modifier.weight(1f))
            if (onSpotify) {
                GlyphButton(Glyph.Close, "Close the tab", {
                    keep()
                    core.apply(Action.ClosePlaylist(id))
                    done()
                }, Modifier.width(48.dp))
            } else {
                val delete = {
                    // An empty playlist has nothing to lose: no second ask.
                    if (deleting || tab.songs == 0u) {
                        core.apply(Action.ClosePlaylist(id))
                        done()
                    } else {
                        keep()
                        deleting = true
                    }
                }
                if (deleting) {
                    TextButton("DELETE ${songs(tab.songs.toInt())}?", delete, lit = true)
                } else {
                    GlyphButton(Glyph.Trash, "Delete the playlist", delete, Modifier.width(48.dp))
                }
            }
        }
        // Only what needs a look: changes not yet sent or refused, why it
        // can't be changed or put on Spotify.
        val others = tab.notFromSpotify.toInt()
        when (val sync = tab.sync) {
            TabSync.Waiting -> "Changes wait to be sent."
            is TabSync.Failed -> "Spotify refused a change: ${sync.reason}"
            else -> when {
                tab.readOnly -> "Someone else's playlist: DUPLICATE it to change it."
                !onSpotify && !signedIn -> "Sign in to put it on Spotify."
                !onSpotify && others > 0 -> "It has ${songs(others)} not from Spotify: Spotify takes only its own."
                else -> null
            }
        }?.let {
            BasicText(it, style = body(13.sp, if (tab.sync is TabSync.Failed) Classic.warning else Classic.label, FontWeight.Normal))
        }
    }
}

/** SORT's choices, in the tab editor's place: one reorders the playlist once. */
@Composable
private fun SortChoices(sort: (SortOrder) -> Unit, cancel: () -> Unit) {
    @Composable
    fun Choice(name: String, order: SortOrder) {
        BasicText(
            name,
            Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .clickable { sort(order) }
                .wrapContentHeight(Alignment.CenterVertically)
                .padding(horizontal = 8.dp),
            body(15.sp, Classic.chrome, FontWeight.Normal),
        )
    }
    Choice("Sort by artist, albums by date", SortOrder.ARTIST_ALBUMS)
    Choice("Sort by artist, songs shuffled", SortOrder.ARTIST_SHUFFLED)
    Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp).height(1.dp).background(Classic.button))
    Choice("Shuffle all songs", SortOrder.SHUFFLED)
    Choice("Reverse", SortOrder.REVERSED)
    Row {
        Box(Modifier.weight(1f))
        TextButton("CANCEL", cancel)
    }
}

/** What the tab editor's buttons do, in their place until OK. */
@Composable
private fun TabHelp(ok: () -> Unit) {
    @Composable
    fun Line(what: @Composable () -> Unit, does: String) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(Modifier.width(84.dp)) { what() }
            BasicText(does, Modifier.weight(1f), body(13.sp, Classic.chrome, FontWeight.Normal))
        }
    }
    @Composable
    fun Word(text: String) = BasicText(text, style = label(color = Classic.lcd))
    @Composable
    fun Mark(glyph: Glyph) = Box(Modifier.size(16.dp).drawBehind { glyph(glyph, Classic.lcd) })
    Line({ Word("NAME") }, "Tap the name in the tab to rename it.")
    Line({ Mark(Glyph.Sort) }, "Sorts or shuffles its songs, once. UNDO, beside the song count, puts them back until the playlist next changes.")
    Line({ Mark(Glyph.Duplicate) }, "Copies it into a new tab here: its songs, not its tie to Spotify.")
    Line({ Mark(Glyph.Share) }, "On a tab on Spotify: shares its playlist's link with another app.")
    Line({ Word("HEADERS") }, "Its songs under headers: where they were added from, or the artist or album of the last sort. Lit while on.")
    Line({ Word("PUT ON SPOTIFY") }, "Makes it a new playlist of yours on Spotify, kept the same as this tab both ways. Only for a tab of Spotify's songs.")
    Line({ Word("ALL MY DEVICES") }, "On a tab on Spotify: it opens by itself on your other devices, at the same song. Lit while on; off closes it there, and it stays on Spotify.")
    Line({ Mark(Glyph.Trash) }, "Deletes the playlist.")
    Line({ Mark(Glyph.Close) }, "On a tab on Spotify: closes the tab. The playlist stays there, and Browse's YOUR SPOTIFY opens it again.")
    Line({ Mark(Glyph.Cloud) }, "On a tab: it's a playlist of yours on Spotify, kept the same both ways. REMOVE FROM SPOTIFY deletes it there; the tab stays, only here.")
    Line({ Mark(Glyph.CloudOutline) }, "Someone else's playlist, followed: it plays and stays the same as theirs, but can't be changed. DUPLICATE it to change it; UNFOLLOW leaves the tab, only here.")
    Line({ Mark(Glyph.Sync) }, "Beside the cloud: on all your devices.")
    Line({ Word("MOVE") }, "Hold a tab and slide it.")
    Line({ Word("DONE") }, "Swipe this panel up, or go back.")
    Row {
        Box(Modifier.weight(1f))
        TextButton("OK", ok, Modifier.width(72.dp))
    }
}

/**
 * The Spotify tab's place, and closing it: Spotless leaves Spotify Connect,
 * and the queue goes on wherever it plays.
 */
@Composable
private fun SpotifyTabEditor(core: Core, id: ULong, at: Int, done: () -> Unit) {
    val tabs = core.tabs.tabs
    Column(
        Modifier.swipesUp(done).fillMaxWidth().padding(8.dp).background(Classic.frame).bevel().grabHandle()
            .padding(start = 8.dp, top = 8.dp, end = 8.dp, bottom = 18.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        BasicText(
            "Your account's queue, with Spotless as a Spotify Connect device. Closed, Spotless leaves Connect; + opens it again.",
            style = body(13.sp, Classic.label, FontWeight.Normal),
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton("◀", { core.apply(Action.MovePlaylist(id, (at - 1).toUInt())) }, enabled = at > 0)
            TextButton("▶", { core.apply(Action.MovePlaylist(id, (at + 1).toUInt())) }, enabled = at < tabs.lastIndex)
            Box(Modifier.weight(1f))
            TextButton("CLOSE", {
                core.apply(Action.ClosePlaylist(id))
                done()
            })
        }
    }
}

@Composable
private fun Summary(core: Core, queue: SpotifyView?, selected: List<ULong>, sending: Send?) {
    val list = core.playlist
    val tab = core.tabs.tabs.firstOrNull { it.id == core.tabs.viewed }
    val selecting = selected.isNotEmpty()
    val text = when {
        selecting -> "${selected.size} SELECTED"
        queue != null && tab != null -> "${songs(queue.toCome.toInt())} TO COME · ${clock(tab.durationMs.toLong())}"
        list != null -> "${songs(list.songs.size)} · ${clock(list.durationMs.toLong())}" +
            // Counted up, as the time left of the song is.
            (list.leftMs?.let { " · ${clock((it.toLong() + 999) / 1000 * 1000)} LEFT" } ?: "")
        else -> ""
    }
    // CLEAR asks once more, and stops asking after a while.
    var clearing by remember(core.tabs.viewed) { mutableStateOf(false) }
    LaunchedEffect(clearing) {
        if (clearing) {
            delay(4000)
            clearing = false
        }
    }
    Row(
        Modifier.fillMaxWidth().height(40.dp).padding(start = 16.dp, end = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicText(text, style = label(12.sp, if (selecting) Classic.current else Classic.label, 0.06.em))
        if (selecting) {
            // LOVE takes the room of the drag's hint.
            val love = core.settings.listenbrainz is ListenBrainz.Connected
            Line(
                when {
                    sending == Send.COPY -> "TAP A TAB TO COPY TO"
                    sending == Send.MOVE -> "TAP A TAB TO MOVE TO"
                    queue != null || love || core.finding?.isNotBlank() == true -> "TAP ADD/DROP · HOLD RANGE"
                    else -> "TAP ADD/DROP · HOLD RANGE · DRAG ≡ REORDERS"
                },
                label(12.sp, if (sending != null) Classic.current else Classic.label, 0.02.em).copy(textAlign = TextAlign.End),
                Modifier.weight(1f),
            )
            if (love) Love(core, queue, selected)
            return@Row
        }
        // Errors show in full below.
        val message = core.message?.takeIf { !it.error }
        // Stop after this song outranks the latest news: Stop, pressed in, says so too.
        val stopping = if (core.player.stopAfter) "STOPS AFTER THIS SONG" else null
        Line(
            if (clearing) "" else stopping ?: message?.text ?: "",
            label(12.sp, Classic.label, 0.02.em).copy(textAlign = TextAlign.End),
            Modifier.weight(1f),
        )
        // Held by another device, the queue only shows until taken over.
        if (queue?.heldBy != null) {
            ChromeButton(
                { core.apply(Action.TakeOverSpotify) },
                Modifier.height(32.dp),
                description = "Take the queue over from ${queue.heldBy}, paused",
            ) {
                BasicText("TAKE OVER", style = label(11.sp, Classic.chrome))
            }
            return@Row
        }
        // FIND, beside CLEAR (or UNDO in its place).
        if (queue == null && list != null && list.songs.isNotEmpty() && !clearing) {
            GlyphButton(Glyph.Find, "Find in this playlist", { core.find("") }, Modifier.height(32.dp).width(44.dp))
        }
        // A playlist just removed from Spotify: UNDO puts it back, while that's the latest news.
        val undo = core.browse.yourSpotify.undo
        if (queue == null && !clearing && undo != null && message?.text == undo && stopping == null) {
            TextButton("UNDO", { core.apply(Action.UndoSpotifyRemoval) }, Modifier.height(32.dp))
            return@Row
        }
        // After a sort or shuffle, UNDO takes that playlist's CLEAR's place until it changes.
        if (queue == null && list != null && core.tabs.reorderUndone == list.id && !clearing) {
            TextButton("UNDO", { core.apply(Action.UndoReorder) }, Modifier.height(32.dp))
            return@Row
        }
        // The queue's CLEAR stops it and empties it.
        val count = if (queue != null) queue.toCome.toInt() else list?.songs?.size ?: 0
        if (count > 0) {
            if (clearing) {
                ChromeButton({
                    if (queue != null) core.apply(Action.ClearSpotify) else list?.let { core.clear(it.id) }
                    clearing = false
                }, Modifier.height(32.dp), on = true) {
                    BasicText("CLEAR ${songs(count)}?", style = label(11.sp, Classic.lcd))
                }
            } else {
                GlyphButton(Glyph.Clear, "Clear", { clearing = true }, Modifier.height(32.dp).width(44.dp))
            }
        }
    }
}

/**
 * The find, in place of the summary: the field, with the keyboard up as it
 * opens; how many of the songs it has; ✕ to close it.
 */
@Composable
private fun FindRow(core: Core) {
    val text = core.finding ?: return
    val list = core.playlist
    val focus = LocalFocusManager.current
    val field = remember { FocusRequester() }
    LaunchedEffect(Unit) { field.requestFocus() }
    Row(
        Modifier.fillMaxWidth().height(40.dp).padding(start = 16.dp, end = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicTextField(
            text,
            { core.find(it) },
            Modifier
                .weight(1f)
                .focusRequester(field)
                // Underlined: it can be typed in.
                .drawBehind {
                    drawLine(Classic.lcd, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
                }
                .semantics { contentDescription = "Find in this playlist" },
            textStyle = body(14.sp, Classic.lcd),
            singleLine = true,
            cursorBrush = SolidColor(Classic.lcd),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
            decorationBox = { inner ->
                if (text.isEmpty()) BasicText("A song, artist or album", style = body(14.sp, Classic.dim))
                inner()
            },
        )
        if (list != null && text.isNotBlank()) {
            BasicText("${list.songs.size} OF ${list.total}", style = label(12.sp, Classic.label, 0.06.em))
        }
        GlyphButton(Glyph.Close, "Close the find", {
            focus.clearFocus()
            core.find(null)
        }, Modifier.height(32.dp).width(44.dp))
    }
}

/** A song being dragged by its handle, and how far. */
private class Drag(val entry: ULong, val from: Int) {
    var offset by mutableFloatStateOf(0f)
}

@Composable
private fun Songs(core: Core, selected: List<ULong>, select: (Set<ULong>) -> Unit, modifier: Modifier) {
    val list = core.playlist
    val row = with(LocalDensity.current) { ROW.toPx() }
    val header = with(LocalDensity.current) { HEADER.toPx() }
    var drag by remember { mutableStateOf<Drag?>(null) }
    // The song a held one selects a range from: the last one picked on its own.
    var anchor by remember(list?.id) { mutableStateOf<ULong?>(null) }
    Box(modifier.fillMaxWidth().padding(horizontal = 8.dp).lcd().padding(2.dp)) {
        if (list == null || list.songs.isEmpty()) {
            val found = core.finding?.isNotBlank() == true && (list?.total ?: 0u) > 0u
            BasicText(
                if (found) "No song here has all of that in its name, its artists' or its album's." else "No songs yet. Add some from Browse.",
                Modifier.padding(16.dp),
                body(color = Classic.dim),
            )
            return@Box
        }
        val songs = list.songs
        // Where each header's run starts, and how far down each song sits.
        val starts = songs.indices.filter { songs[it].header != null }
        val ends = songs.indices.filter { songs[it].endsRun }
        val end = with(LocalDensity.current) { RUN_END.toPx() }
        val tops = FloatArray(songs.size)
        var y = 0f
        for (i in songs.indices) {
            if (i in starts) y += header
            if (i in ends) y += end
            tops[i] = y
            y += row
        }
        /** Where the dragged song would land: the song whose place is nearest. */
        fun target(d: Drag): Int {
            val at = tops[d.from] + d.offset
            return songs.indices.minBy { abs(tops[it] - at) }
        }
        // Opened on the cursor's song, with the row above it in sight.
        fun opening(): Int {
            val at = songs.indexOfFirst { it.entry == list.cursor }
            return if (at > 0) at + starts.count { it <= at } + ends.count { it <= at } - 1 else 0
        }
        val state = remember(list.id) { LazyListState(opening()) }
        // A tap on the player's song glides it there again: in a scope of
        // its own, or clearing the jump would end this effect, and the
        // glide with it.
        val gliding = rememberCoroutineScope()
        LaunchedEffect(core.jump, list.id, core.finding) {
            if (core.jump == list.id) {
                // A song the find hides is shown by closing it.
                if (list.cursor != null && songs.none { it.entry == list.cursor }) {
                    core.find(null)
                    return@LaunchedEffect
                }
                core.jump = null
                gliding.launch { state.glideTo(opening()) }
            }
        }
        // What's found shows from the top as it's typed.
        LaunchedEffect(core.finding) {
            if (core.finding != null) state.scrollToItem(0)
        }
        val narrowed = core.finding?.isNotBlank() == true
        val widest = songs.maxOfOrNull { it.number.toInt() } ?: 0
        ScrollingList(state, Modifier.fillMaxSize()) {
            songs.forEachIndexed { index, song ->
                if (index in starts) {
                    val header = song.header!!
                    val run = songs.subList(index, index + header.songs.toInt()).map { it.entry }
                    val all = selected.containsAll(run)
                    item(key = "header ${song.entry}") {
                        RunHeader(
                            header, all,
                            tap = {
                                when {
                                    selected.isEmpty() -> core.apply(Action.PlayEntry(list.id, song.entry))
                                    all -> select((selected - run.toSet()).toSet())
                                    else -> select((selected + run).toSet())
                                }
                            },
                            hold = {
                                anchor = song.entry
                                select((selected + run).toSet())
                            },
                        )
                    }
                }
                if (song.endsRun) item(key = "end ${song.entry}") { RunEnd() }
                item(key = song.entry.toLong()) {
                    val chosen = song.entry in selected
                    val d = drag
                    // The dragged song follows the finger; the ones it passes take
                    // the place next to theirs, over any header between.
                    val shift = when {
                        d == null -> 0f
                        d.entry == song.entry -> d.offset
                        index in (d.from + 1)..target(d) -> tops[index - 1] - tops[index]
                        index in target(d) until d.from -> tops[index + 1] - tops[index]
                        else -> 0f
                    }
                    SongRow(
                        song.number.toInt(), song,
                        widest = widest,
                        faded = song.asleep,
                        current = song.entry == list.cursor,
                        chosen = chosen,
                        selecting = selected.isNotEmpty(),
                        lifted = d?.entry == song.entry,
                        modifier = Modifier.zIndex(if (d?.entry == song.entry) 1f else 0f).graphicsLayer { translationY = shift },
                        tap = {
                            when {
                                selected.isEmpty() -> core.apply(Action.PlayEntry(list.id, song.entry))
                                chosen -> select((selected - song.entry).toSet())
                                else -> {
                                    anchor = song.entry
                                    select((selected + song.entry).toSet())
                                }
                            }
                        },
                        hold = {
                            val from = list.songs.indexOfFirst { it.entry == anchor }
                            if (anchor in selected && from >= 0) {
                                val range = list.songs.slice(minOf(from, index)..maxOf(from, index))
                                select((selected + range.map { it.entry }).toSet())
                            } else {
                                anchor = song.entry
                                select((selected + song.entry).toSet())
                            }
                        },
                        // Narrowed, where a song would land among those hidden can't be
                        // seen; someone else's playlist keeps its order.
                        handle = if (narrowed || readOnly(core)) null else Modifier.pointerInput(song.entry, index, selected, starts, songs.size) {
                            detectDragGestures(
                                onDragStart = { drag = Drag(song.entry, index) },
                                onDrag = { change, amount ->
                                    change.consume()
                                    drag?.let { it.offset += amount.y }
                                },
                                onDragEnd = {
                                    drag?.let { done ->
                                        val to = target(done)
                                        if (to != done.from) {
                                            // A selected song takes the rest of the selection along.
                                            val moved = if (chosen) selected else listOf(song.entry)
                                            val before = if (to < done.from) to else to + 1
                                            core.apply(Action.Move(moved, before.toUInt()))
                                        }
                                    }
                                    drag = null
                                },
                                onDragCancel = { drag = null },
                            )
                        },
                    )
                }
            }
        }
    }
}

/** An empty header, ending the run above so the songs below don't read as part of it. */
@Composable
private fun RunEnd() {
    Row(
        Modifier.fillMaxWidth().height(RUN_END).background(Classic.playingRow).padding(start = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(3.dp).fillMaxHeight().background(Classic.lcd))
    }
}

/**
 * Above a run of songs from one album or one source: its name, and what
 * it is or whose (an album's artist, "Spotify playlist").
 */
@Composable
private fun RunHeader(header: Header, chosen: Boolean, tap: () -> Unit, hold: () -> Unit) {
    val name = header.name
    val detail = header.detail
    Row(
        Modifier
            .fillMaxWidth()
            .height(HEADER)
            .background(if (chosen) Classic.selected else Classic.playingRow)
            .combinedClickable(onLongClick = hold, onClick = tap)
            .semantics { contentDescription = listOfNotNull(name, detail).joinToString(", ") }
            .padding(start = 10.dp, end = 18.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(3.dp).height(14.dp).background(if (chosen) Classic.current else Classic.lcd))
        val text = buildAnnotatedString {
            withStyle(SpanStyle(color = if (chosen) Classic.current else Classic.lcd)) { append(name.uppercase()) }
            if (detail != null) {
                withStyle(SpanStyle(color = if (chosen) Color(0xFFD6DCFF) else Classic.dim)) {
                    append("  ·  ${detail.uppercase()}")
                }
            }
        }
        BasicText(
            text,
            Modifier.weight(1f),
            label(12.sp, spacing = 0.06.em),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * A song: its number (none in the queue), title, artists, Q mark, a
 * heart if it's loved on ListenBrainz, and length, and while selecting the handle that moves it (none where songs
 * can't move). A song played already is [faded].
 */
@Composable
private fun SongRow(
    number: Int?,
    song: Song,
    current: Boolean,
    chosen: Boolean,
    selecting: Boolean,
    lifted: Boolean,
    modifier: Modifier,
    tap: () -> Unit,
    hold: () -> Unit,
    handle: Modifier?,
    faded: Boolean = false,
    widest: Int = 0,
) {
    val fg = when {
        current || chosen -> Classic.current
        faded -> Classic.dim
        else -> Classic.list
    }
    val sub = when {
        chosen -> Color(0xFFD6DCFF)
        current -> Classic.chrome
        else -> Classic.dim
    }
    val bg = when {
        chosen -> Classic.selected
        current -> Classic.playingRow
        lifted -> Classic.button
        else -> Color.Black
    }
    Row(
        modifier
            .fillMaxWidth()
            .height(ROW)
            .background(bg)
            .combinedClickable(onLongClick = hold, onClick = tap)
            .padding(
                start = (if (number == null) 12.dp else 8.dp) + (if (song.under) UNDER_INDENT else 0.dp),
                end = if (selecting && handle != null) 4.dp else 18.dp,
            ),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (number != null) {
            SongNumber(number, widest, 30.dp, if (current || chosen) Classic.current else Classic.dim)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Line(song.track.title, body(color = fg))
            // The album too, where no header says it.
            val artists = song.track.artists.joinToString(", ") { it.name }
            Line(song.album?.let { "$artists · $it" } ?: artists, body(13.sp, sub, FontWeight.Normal))
        }
        song.mark?.let { BasicText("Q$it", style = mono(13.sp, Classic.lcd)) }
        if (song.loved) Box(Modifier.size(13.dp).drawBehind { glyph(Glyph.Heart, fg) })
        BasicText(clock(song.track.durationMs.toLong()), style = mono(color = fg))
        if (selecting && handle != null) {
            Box(
                handle
                    .width(40.dp)
                    .height(44.dp)
                    .semantics { contentDescription = "Drag to move" },
                contentAlignment = Alignment.Center,
            ) {
                Box(Modifier.size(18.dp).drawBehind { glyph(Glyph.Menu, sub) })
            }
        }
    }
}

/**
 * The Spotify tab's songs: what played, dimmed; the song playing; then
 * each run to come under its heading. Tapping a song to come plays the
 * queue here from it, taking it over from another device; tapping the song
 * playing plays it here. While another device holds the queue, the tab
 * only shows it: TAKE OVER, on the line above, brings it here paused.
 */
@Composable
private fun QueueSongs(core: Core, queue: SpotifyView, selected: List<ULong>, select: (Set<ULong>) -> Unit, modifier: Modifier) {
    val id = core.tabs.viewed
    val songs = queueSongs(queue)
    var anchor by remember { mutableStateOf<ULong?>(null) }
    val state = rememberLazyListState()
    // Opened on the song playing, below the ones played.
    val now = queue.rows.indexOfFirst { it is SpotifyRow.Song && it.played == Played.NOW }
    LaunchedEffect(now >= 0) {
        if (now > 0) state.scrollToItem(now - 1)
    }
    // A tap on the player's song glides it there again, in a scope of its
    // own (see Songs).
    val gliding = rememberCoroutineScope()
    LaunchedEffect(core.jump, id) {
        if (core.jump == id) {
            core.jump = null
            gliding.launch { state.glideTo((now - 1).coerceAtLeast(0)) }
        }
    }
    Column(modifier.fillMaxWidth().padding(horizontal = 8.dp).lcd().padding(2.dp)) {
        // Where it plays, always in sight: what can be done follows from it.
        Line(
            queue.whereItPlays,
            body(14.sp, Classic.lcd, FontWeight.SemiBold),
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
        )
        if (songs.none { it.played != Played.BEFORE }) {
            BasicText(
                if (queue.takesSongs) {
                    "Nothing to play. Add songs from Browse, or play something on another device."
                } else {
                    "Nothing to play. Play something on another device, or pick Spotless in Spotify's list of devices."
                },
                Modifier.padding(16.dp),
                body(color = Classic.dim),
            )
            return@Column
        }
        ScrollingList(state, Modifier.fillMaxSize()) {
            for (row in queue.rows) {
                when (row) {
                    is SpotifyRow.Heading -> item {
                        Box(
                            Modifier.fillMaxWidth().height(HEADER).background(Classic.playingRow).padding(start = 12.dp),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            Line(row.title.uppercase(), label(12.sp, Classic.lcd, 0.06.em))
                        }
                    }
                    is SpotifyRow.Song -> item(key = row.entry.toLong()) {
                        val chosen = row.entry in selected
                        val index = songs.indexOf(row)
                        SongRow(
                            null, Song(row.entry, 0u, row.track, null, null, false, false, null, row.loved, false),
                            current = row.played == Played.NOW,
                            chosen = chosen,
                            selecting = selected.isNotEmpty(),
                            lifted = false,
                            modifier = Modifier,
                            tap = {
                                when {
                                    // What played before can't be played from.
                                    selected.isEmpty() -> if (row.played != Played.BEFORE) core.apply(Action.PlayEntry(id, row.entry))
                                    chosen -> select((selected - row.entry).toSet())
                                    else -> {
                                        anchor = row.entry
                                        select((selected + row.entry).toSet())
                                    }
                                }
                            },
                            hold = {
                                val from = songs.indexOfFirst { it.entry == anchor }
                                if (anchor in selected && from >= 0) {
                                    val range = songs.slice(minOf(from, index)..maxOf(from, index))
                                    select((selected + range.map { it.entry }).toSet())
                                } else {
                                    anchor = row.entry
                                    select((selected + row.entry).toSet())
                                }
                            },
                            handle = null,
                            faded = row.played == Played.BEFORE,
                        )
                    }
                }
            }
        }
    }
}
