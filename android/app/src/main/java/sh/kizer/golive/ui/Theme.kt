package sh.kizer.golive.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import sh.kizer.golive.Level
import sh.kizer.golive.Spec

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

/** Status colours (shared/spec.json's levels), fixed in both themes and always shown with a label. */
fun Level.color(): Color = Color(Spec.LEVEL_COLORS[ordinal])

/**
 * Who heard a reading, in golive-server's fixed categorical order
 * (shared/spec.json's palette, as its dashboard draws them): the desktop
 * first, then paired phones by pairing order. Colour follows the receiver,
 * so a filter never repaints one; more phones than slots share the last
 * rather than cycling. Always shown with a name beside it.
 */
fun receiverColor(id: Long?, phoneIds: List<Long>, dark: Boolean): Color {
    val slots = if (dark) Spec.RECEIVERS_DARK else Spec.RECEIVERS_LIGHT
    val slot = if (id == null) 0 else ((phoneIds.indexOf(id).takeIf { it >= 0 } ?: phoneIds.size) + 1).coerceAtMost(slots.size - 1)
    return Color(slots[slot])
}

/** A bucket heard by more than one receiver. */
fun mixedColor(dark: Boolean): Color = Color(if (dark) Spec.MIXED_DARK else Spec.MIXED_LIGHT)

/** A one-hue ramp, light to dark (reversed in dark mode), for days of metrics without health bands. */
fun sequentialRamp(dark: Boolean): List<Color> = (if (dark) Spec.SEQUENTIAL_DARK else Spec.SEQUENTIAL_LIGHT).map { Color(it) }

/** White or near-black text on [fill], whichever reads better. */
fun inkOn(fill: Color): Color = if (fill.luminance() > 0.4f) Color(0xFF0B0B0B) else Color.White
