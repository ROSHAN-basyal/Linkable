package dev.linkable.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.linkable.app.R
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.Connection

/** Title, the PC on the right, and a readable column below. */
@Composable
fun PageFrame(
    title: String,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
    trailing: @Composable () -> Unit = {},
    content: @Composable () -> Unit,
) = Box(
    modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)),
    contentAlignment = Alignment.TopCenter,
) {
    Column(Modifier.widthIn(max = ContentWidth).fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = if (onBack == null) Margin else 4.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            // With an arrow, the title starts where the rows below it start.
            horizontalArrangement = Arrangement.spacedBy(if (onBack == null) 8.dp else 4.dp),
        ) {
            onBack?.let { IconAction(R.drawable.ic_back, stringResource(R.string.back), it) }
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                style = Linkable.title,
                color = Linkable.colors.ink,
                maxLines = 1,
                autoSize = TextAutoSize.StepBased(minFontSize = 14.sp, maxFontSize = Linkable.title.fontSize),
            )
            trailing()
        }
        content()
    }
}

/** Which PC this is about, and how it is doing. Opens its page. */
@Composable
fun PcButton(name: String, connection: Connection, onClick: () -> Unit, modifier: Modifier = Modifier) = Row(
    modifier
        .widthIn(max = 210.dp)
        .clip(Linkable.control)
        .clickable(role = Role.Button, onClickLabel = stringResource(R.string.open_pc_page), onClick = onClick)
        .heightIn(min = 48.dp)
        .padding(horizontal = 12.dp, vertical = 4.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(8.dp),
) {
    Column(Modifier.weight(1f, fill = false), horizontalAlignment = Alignment.End) {
        Text(name, style = Linkable.label, color = Linkable.colors.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(shortState(connection), style = Linkable.label, color = Linkable.colors.ink2, maxLines = 2, textAlign = TextAlign.End)
    }
    SmallIcon(R.drawable.ic_pc)
}

fun listPadding(bottom: androidx.compose.ui.unit.Dp) = PaddingValues(bottom = bottom + 16.dp)
