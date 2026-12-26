package dev.linkable.app.terminal

import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.addOutline
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInParent
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.SignalDot
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.app.ui.theme.slabFor
import dev.linkable.core.api.TerminalInfo
import kotlin.math.abs

private val TabsEdge = 8.dp

/** Named tabs. The open one is a piece of the slab below it, and it follows the finger while a page turns. */
@Suppress("FrequentlyChangingValue") // Only while a page turns, and only a few short words change their colour.
@Composable
fun TerminalTabs(terminals: List<TerminalInfo>, pager: PagerState, onSelect: (Int) -> Unit, modifier: Modifier = Modifier) {
    val scroll = rememberScrollState()
    val places = remember { mutableStateMapOf<String, Rect>() }
    val colors = Linkable.colors
    val slab = slabFor(terminals.getOrNull(pager.currentPage)?.dark)
    // Places are measured inside this margin, and drawn outside it.
    val edge = with(LocalDensity.current) { TabsEdge.toPx() }

    LaunchedEffect(pager.currentPage, terminals.size) {
        val place = terminals.getOrNull(pager.currentPage)?.let { places[it.id] } ?: return@LaunchedEffect
        scroll.animateScrollTo((place.center.x + edge - scroll.viewportSize / 2).toInt().coerceAtLeast(0))
    }

    Row(
        modifier
            .fillMaxHeight()
            .horizontalScroll(scroll)
            .drawBehind {
                val position = pager.currentPage + pager.currentPageOffsetFraction
                val from = terminals.getOrNull(position.toInt())?.let { places[it.id] } ?: return@drawBehind
                val to = terminals.getOrNull(position.toInt() + 1)?.let { places[it.id] } ?: from
                val place = lerp(from, to, position - position.toInt()).translate(edge, 0f)
                val radius = CornerRadius(6.dp.toPx())
                val shape = RoundRect(place.copy(top = 6.dp.toPx(), bottom = size.height), radius, radius, CornerRadius.Zero, CornerRadius.Zero)
                drawPath(Path().apply { addOutline(Outline.Rounded(shape)) }, slab.ground)
                drawRect(
                    colors.petrol,
                    Offset(place.left + radius.x, 6.dp.toPx()),
                    Size(place.width - radius.x * 2, 2.dp.toPx()),
                )
            }
            .padding(horizontal = TabsEdge),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        terminals.forEachIndexed { index, info ->
            val nearness = (1f - abs(pager.currentPage + pager.currentPageOffsetFraction - index)).coerceIn(0f, 1f)
            Tab(
                info = info,
                selected = index == pager.currentPage,
                nearness = nearness,
                onSelect = { onSelect(index) },
                modifier = Modifier.onPlaced { places[info.id] = it.boundsInParent() },
            )
        }
    }
}

@Composable
private fun Tab(info: TerminalInfo, selected: Boolean, nearness: Float, onSelect: () -> Unit, modifier: Modifier) {
    val colors = Linkable.colors
    val slab = slabFor(info.dark)
    val (folder, program) = tabName(info)
    val spoken = listOfNotNull(
        folder,
        program,
        when {
            info.attention -> stringResource(R.string.terminal_needs_you)
            info.busy -> stringResource(R.string.terminal_running)
            else -> null
        },
    ).joinToString()
    val select by rememberUpdatedState(onSelect)
    Row(
        modifier
            .fillMaxHeight()
            .clearAndSetSemantics {
                contentDescription = spoken
                role = Role.Tab
                this.selected = selected
                onClick { select(); true }
            }
            // Not a normal click: that would take the focus and close the keyboard.
            .pointerInput(Unit) { detectTapGestures { select() } }
            .widthIn(min = 64.dp, max = 220.dp)
            .padding(start = 14.dp, end = 14.dp, top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        Text(
            buildAnnotatedString {
                withStyle(SpanStyle(color = lerp(colors.ink, slab.text, nearness))) { append(folder) }
                program?.let { withStyle(SpanStyle(color = lerp(colors.ink2, slab.dim, nearness))) { append(" $it") } }
            },
            Modifier.weight(1f, fill = false),
            style = Linkable.mono,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (info.attention) SignalDot(onSlab = nearness > .5f)
    }
}
