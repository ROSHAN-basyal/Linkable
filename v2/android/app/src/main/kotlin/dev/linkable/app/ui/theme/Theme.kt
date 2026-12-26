package dev.linkable.app.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.linkable.app.R

private val LocalColors = staticCompositionLocalOf { LightColors }

/** Text that exists on the PC letter for letter. */
val Mono = FontFamily(Font(R.font.adwaita_mono))

object Linkable {
    val colors: LinkableColors @Composable get() = LocalColors.current

    val key = RoundedCornerShape(6.dp)
    val control = RoundedCornerShape(10.dp)
    val slab = RoundedCornerShape(14.dp)

    val title = TextStyle(fontSize = 24.sp, lineHeight = 32.sp, fontWeight = FontWeight.Medium)
    val heading = TextStyle(fontSize = 18.sp, lineHeight = 26.sp, fontWeight = FontWeight.Medium)
    val row = TextStyle(fontSize = 16.sp, lineHeight = 22.sp)
    val button = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium)
    val support = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontFeatureSettings = "tnum")
    val label = TextStyle(fontSize = 13.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium)
    val mono = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontFamily = Mono)
    val command = TextStyle(fontSize = 18.sp, lineHeight = 26.sp, fontFamily = Mono)
    val code = TextStyle(fontSize = 44.sp, lineHeight = 56.sp, fontFamily = Mono)
}

@Composable
fun LinkableTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val colors = if (dark) DarkColors else LightColors
    CompositionLocalProvider(LocalColors provides colors) {
        MaterialTheme(
            colorScheme = colors.toMaterial(),
            typography = Typography(
                titleLarge = Linkable.title,
                headlineSmall = Linkable.heading,
                bodyLarge = Linkable.row,
                bodyMedium = Linkable.support,
                bodySmall = Linkable.support,
                labelLarge = Linkable.button,
                labelMedium = Linkable.label,
            ),
            shapes = Shapes(
                extraSmall = Linkable.control,
                small = Linkable.control,
                medium = Linkable.slab,
                large = Linkable.slab,
                extraLarge = Linkable.slab,
            ),
            content = content,
        )
    }
}

/** Material parts (switches, menus, dialogs, text fields) take their colours from here. */
private fun LinkableColors.toMaterial() = (if (dark) darkColorScheme() else lightColorScheme()).copy(
    primary = petrol,
    onPrimary = onPetrol,
    primaryContainer = petrolSoft,
    onPrimaryContainer = onPetrolSoft,
    secondary = petrol,
    onSecondary = onPetrol,
    secondaryContainer = petrolSoft,
    onSecondaryContainer = onPetrolSoft,
    tertiary = signalInk,
    background = ground,
    onBackground = ink,
    surface = ground,
    onSurface = ink,
    surfaceVariant = sunk,
    onSurfaceVariant = ink2,
    surfaceTint = petrol,
    surfaceContainerLowest = ground,
    surfaceContainerLow = raised,
    surfaceContainer = raised,
    surfaceContainerHigh = raised,
    surfaceContainerHighest = sunk,
    inverseSurface = ink,
    inverseOnSurface = ground,
    inversePrimary = if (dark) LightColors.petrol else DarkColors.petrol,
    outline = ink2,
    outlineVariant = line,
    error = brick,
    onError = onBrick,
    errorContainer = brickSoft,
    onErrorContainer = ink,
)
