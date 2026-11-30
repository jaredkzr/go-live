package sh.kizer.golive.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import sh.kizer.golive.Level

// kizer.sh's warm palette.
private val Light = lightColorScheme(
    primary = Color(0xFFB5501F),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFF6DCCB),
    onPrimaryContainer = Color(0xFF4A1C05),
    background = Color(0xFFFBF7F0),
    onBackground = Color(0xFF221A16),
    surface = Color(0xFFFBF7F0),
    onSurface = Color(0xFF221A16),
    surfaceContainer = Color(0xFFFFFFFF),
    surfaceContainerHigh = Color(0xFFF4ECE1),
    surfaceContainerHighest = Color(0xFFEEE4D6),
    onSurfaceVariant = Color(0xFF6E6058),
    outline = Color(0xFFCDBFAE),
    outlineVariant = Color(0xFFE8DCCB),
    secondaryContainer = Color(0xFFF6DCCB),
    onSecondaryContainer = Color(0xFF4A1C05),
    error = Color(0xFFB3261E),
)

private val Dark = darkColorScheme(
    primary = Color(0xFFF0A070),
    onPrimary = Color(0xFF1A1210),
    primaryContainer = Color(0xFF5C2A10),
    onPrimaryContainer = Color(0xFFF6DCCB),
    background = Color(0xFF1A1210),
    onBackground = Color(0xFFF2E6D6),
    surface = Color(0xFF1A1210),
    onSurface = Color(0xFFF2E6D6),
    surfaceContainer = Color(0xFF241A17),
    surfaceContainerHigh = Color(0xFF2C211D),
    surfaceContainerHighest = Color(0xFF362924),
    onSurfaceVariant = Color(0xFFB8A898),
    outline = Color(0xFF5A4A40),
    outlineVariant = Color(0xFF3A2C26),
    secondaryContainer = Color(0xFF5C2A10),
    onSecondaryContainer = Color(0xFFF6DCCB),
    error = Color(0xFFF2B8B5),
)

@Composable
fun GoLiveTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Dark else Light, content = content)
}

/** Status colours, fixed in both themes and always shown with a label. */
fun Level.color(): Color = when (this) {
    Level.GOOD -> Color(0xFF0CA30C)
    Level.MODERATE -> Color(0xFFFAB219)
    Level.POOR -> Color(0xFFEC835A)
    Level.BAD -> Color(0xFFD03B3B)
    Level.VERY_BAD -> Color(0xFF8F3F97)
    Level.HAZARDOUS -> Color(0xFF7E0023)
}

/**
 * Who heard a reading, in golive-server's fixed categorical order (as its
 * dashboard draws them): the desktop first, then paired phones by pairing
 * order. Colour follows the receiver, so a filter never repaints one; more
 * phones than slots share the last rather than cycling. Always shown with a
 * name beside it.
 */
private val RECEIVERS_LIGHT = listOf(0xFF257DE0, 0xFFF47230, 0xFF00B894, 0xFFF2A600, 0xFFEE7FAC, 0xFF008A17, 0xFF6A4CE2, 0xFFEC4647)
private val RECEIVERS_DARK = listOf(0xFF338CED, 0xFFE76624, 0xFF00A888, 0xFFD28E05, 0xFFE24D8B, 0xFF0AAC23, 0xFF9887EF, 0xFFEB6263)

/** The colour of receiver [id] (null: the desktop) among phones paired in [phoneIds] order. */
fun receiverColor(id: Long?, phoneIds: List<Long>, dark: Boolean): Color {
    val slots = if (dark) RECEIVERS_DARK else RECEIVERS_LIGHT
    val slot = if (id == null) 0 else ((phoneIds.indexOf(id).takeIf { it >= 0 } ?: phoneIds.size) + 1).coerceAtMost(slots.size - 1)
    return Color(slots[slot])
}

/** A bucket heard by more than one receiver. */
fun mixedColor(dark: Boolean): Color = Color(if (dark) 0xFF6B6B6B else 0xFF9C9C9C)

/** A one-hue ramp, light to dark (reversed in dark mode), for days of metrics without health bands. */
fun sequentialRamp(dark: Boolean): List<Color> =
    (if (dark) listOf(0xFF0E3D7E, 0xFF0F4A96, 0xFF1B64BE, 0xFF257DE0, 0xFF519CED, 0xFF84B9F3, 0xFFB6D5F8)
    else listOf(0xFFCCE3FD, 0xFF9DC8F7, 0xFF6AABF1, 0xFF338CED, 0xFF2370CD, 0xFF1757AC, 0xFF0E3D7E)).map { Color(it) }

/** White or near-black text on [fill], whichever reads better. */
fun inkOn(fill: Color): Color = if (fill.luminance() > 0.4f) Color(0xFF0B0B0B) else Color.White
