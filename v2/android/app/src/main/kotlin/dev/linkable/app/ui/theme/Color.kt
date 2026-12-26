package dev.linkable.app.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color

/** The palette of docs/DESIGN.md, section 2. */
@Immutable
data class LinkableColors(
    val dark: Boolean,
    val ground: Color,
    val raised: Color,
    val sunk: Color,
    val line: Color,
    val ink: Color,
    val ink2: Color,
    val petrol: Color,
    val onPetrol: Color,
    val petrolSoft: Color,
    val onPetrolSoft: Color,
    val signal: Color,
    val onSignal: Color,
    val signalInk: Color,
    val brick: Color,
    val onBrick: Color,
    val brickSoft: Color,
)

val LightColors = LinkableColors(
    dark = false,
    ground = Color(0xFFF3F7F5),
    raised = Color(0xFFFFFFFF),
    sunk = Color(0xFFE4EBE8),
    line = Color(0xFFC6D2CE),
    ink = Color(0xFF13211F),
    ink2 = Color(0xFF4B5D59),
    petrol = Color(0xFF12615C),
    onPetrol = Color(0xFFFFFFFF),
    petrolSoft = Color(0xFFCDE5E0),
    onPetrolSoft = Color(0xFF0A3E3A),
    signal = Color(0xFFFFC24D),
    onSignal = Color(0xFF2B1D00),
    signalInk = Color(0xFF7A5200),
    brick = Color(0xFFA3301E),
    onBrick = Color(0xFFFFFFFF),
    brickSoft = Color(0xFFF9DFD8),
)

val DarkColors = LinkableColors(
    dark = true,
    ground = Color(0xFF101A19),
    raised = Color(0xFF182423),
    sunk = Color(0xFF0B1211),
    line = Color(0xFF2C3D3A),
    ink = Color(0xFFE3ECE9),
    ink2 = Color(0xFFA0B3AE),
    petrol = Color(0xFF83D0C5),
    onPetrol = Color(0xFF05211E),
    petrolSoft = Color(0xFF1E443F),
    onPetrolSoft = Color(0xFFC4ECE5),
    signal = Color(0xFFFFC24D),
    onSignal = Color(0xFF2B1D00),
    signalInk = Color(0xFFFFC24D),
    brick = Color(0xFFFFA08A),
    onBrick = Color(0xFF3F0E04),
    brickSoft = Color(0xFF4C2018),
)

/** Colours of a terminal. [ansi] holds the 8 normal colours followed by the 8 bright ones. */
@Immutable
data class SlabColors(val ground: Color, val text: Color, val dim: Color, val cursor: Color, val ansi: List<Color>)

val DarkSlab = SlabColors(
    ground = Color(0xFF0B1312),
    text = Color(0xFFDCE5E2),
    dim = Color(0xFF8FA39E),
    cursor = Color(0xFFFFC24D),
    ansi = listOf(
        0xFF33423F, 0xFFF07A63, 0xFF7CC58A, 0xFFE3B45C, 0xFF76AEE8, 0xFFCF97D6, 0xFF6CC7C3, 0xFFC9D4D1,
        0xFF768985, 0xFFFF9C86, 0xFF9ADDA6, 0xFFF6CF82, 0xFF9CC8F7, 0xFFE2B4E8, 0xFF93DFDB, 0xFFF4F8F7,
    ).map(::Color),
)

val LightSlab = SlabColors(
    ground = Color(0xFFFBFCFB),
    text = Color(0xFF1B2927),
    dim = Color(0xFF5C6B68),
    cursor = Color(0xFFB87400),
    ansi = listOf(
        0xFF1B2927, 0xFFB0301C, 0xFF256B36, 0xFF7C5700, 0xFF1F5FA8, 0xFF86388F, 0xFF0F6A68, 0xFF5C6B68,
        0xFF6B7B77, 0xFFC5442F, 0xFF2F7D42, 0xFF8C6400, 0xFF2F72C2, 0xFF9C4BA6, 0xFF1A7C79, 0xFF3B4A47,
    ).map(::Color),
)

/** Programs choose colours for the PC's terminal, so the phone follows its background; unknown means dark. */
fun slabFor(pcIsDark: Boolean?): SlabColors = if (pcIsDark == false) LightSlab else DarkSlab
