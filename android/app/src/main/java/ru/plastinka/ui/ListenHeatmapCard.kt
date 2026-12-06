package ru.plastinka.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.withFrameNanos
import java.time.LocalDate
import ru.plastinka.data.HEAT_ROW_LABELS
import ru.plastinka.data.heatDayInfo
import ru.plastinka.data.heatGrid
import ru.plastinka.data.heatSummary
import ru.plastinka.data.heatYears

private val CELL = 11.dp
private val GAP = 3.dp
private val CORNER = 2.dp

/** Цвета уровней 0..4: нейтральный и акцент с альфой 0,25 / 0,5 / 0,75 / 1. */
@Composable
private fun heatColors(): List<Color> {
    val accent = Pl.accent
    return listOf(
        Pl.surface3,
        accent.copy(alpha = 0.25f),
        accent.copy(alpha = 0.5f),
        accent.copy(alpha = 0.75f),
        accent,
    )
}

/**
 * Карточка «Карта прослушиваний»: итог за год, кнопки годов (если лет больше
 * одного), карта в горизонтальной прокрутке, сведения о выбранном дне и легенда.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ListenHeatmapCard(days: Map<LocalDate, Long>, today: LocalDate) {
    var chosen by remember { mutableStateOf<Int?>(null) }
    var selected by remember { mutableStateOf<LocalDate?>(null) }
    val years = remember(days, today) { heatYears(days, today) }
    // Выбранный год пропал из списка (данные сброшены): возвращаемся к текущему.
    val year = chosen?.takeIf { it in years } ?: today.year
    val grid = remember(days, year, today) { heatGrid(days, year, today) }
    val colors = heatColors()
    val shape = RoundedCornerShape(20.dp)
    Column(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(Pl.surface1, shape)
            .border(1.dp, Pl.border, shape)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // Итог и годы в одной строке; не влезли — годы переносятся ниже.
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            // С кнопками годов (36 dp) итог стоит по их центру.
            Box(Modifier.height(if (years.size > 1) 36.dp else 20.dp), contentAlignment = Alignment.CenterStart) {
                PlText(heatSummary(year, grid.total), PlType.bodyStrong)
            }
            if (years.size > 1) {
                for (item in years) {
                    Chip(item.toString(), selected = item == year, onClick = {
                        chosen = item
                        selected = null
                    })
                }
            }
        }
        HeatMap(grid, colors, selected, year, today) { selected = it }
        val cell = grid.cells.firstOrNull { it.date == selected && !it.future }
        Row(verticalAlignment = Alignment.CenterVertically) {
            PlText(
                heatDayInfo(cell?.date, cell?.secs ?: 0L),
                PlType.secondary,
                Pl.text2,
                Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            PlText("Меньше", PlType.caption, Pl.text3)
            Spacer(Modifier.width(4.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(GAP)) {
                for (color in colors) {
                    Box(Modifier.size(CELL).clip(RoundedCornerShape(CORNER)).background(color))
                }
            }
            Spacer(Modifier.width(4.dp))
            PlText("Больше", PlType.caption, Pl.text3)
        }
    }
}

/** Подписи строк слева (не прокручиваются) и прокручиваемая карта: подписи месяцев и клетки. */
@Composable
private fun HeatMap(
    grid: ru.plastinka.data.HeatGrid,
    colors: List<Color>,
    selected: LocalDate?,
    year: Int,
    today: LocalDate,
    onSelect: (LocalDate) -> Unit,
) {
    val scroll = rememberScrollState()
    var viewport by remember { mutableIntStateOf(0) }
    val pitch = CELL + GAP
    val pitchPx = with(LocalDensity.current) { pitch.toPx() }
    // Текущий год: столбец сегодняшнего дня виден у правого края с запасом в 2 столбца;
    // прошлые годы — к концу. Ждём кадр, пока карта разложится.
    LaunchedEffect(year, grid.columns, viewport) {
        if (viewport == 0) return@LaunchedEffect
        withFrameNanos { }
        val todayCol = grid.cells.firstOrNull { it.date == today }?.col
        val target = if (todayCol != null) {
            ((todayCol + 3) * pitchPx - viewport).toInt().coerceIn(0, scroll.maxValue)
        } else {
            scroll.maxValue
        }
        scroll.scrollTo(target)
    }
    val labelHeight = 14.dp
    val outline = Pl.text
    val futureColor = Pl.surface3.copy(alpha = 0.4f)
    val byPlace = remember(grid) { grid.cells.associateBy { it.col * 7 + it.row } }
    Row {
        Box(Modifier.padding(top = labelHeight + 2.dp).width(24.dp).height(pitch * 7 - GAP)) {
            for ((row, text) in HEAT_ROW_LABELS) {
                PlText(text, PlType.caption, Pl.text3, Modifier.offset(y = pitch * row - 3.dp), maxLines = 1)
            }
        }
        Column(
            Modifier
                .weight(1f)
                .onSizeChanged { viewport = it.width }
                .horizontalScroll(scroll),
        ) {
            Box(Modifier.height(labelHeight).width(pitch * grid.columns)) {
                for (label in grid.labels) {
                    PlText(label.text, PlType.caption, Pl.text3, Modifier.offset(x = pitch * label.col), maxLines = 1)
                }
            }
            Spacer(Modifier.height(2.dp))
            Canvas(
                Modifier
                    .width((pitch * grid.columns - GAP).coerceAtLeast(0.dp))
                    .height(pitch * 7 - GAP)
                    .pointerInput(grid) {
                        detectTapGestures { tap ->
                            val step = pitch.toPx()
                            val col = (tap.x / step).toInt()
                            val row = (tap.y / step).toInt()
                            byPlace[col * 7 + row]?.takeIf { !it.future }?.let { onSelect(it.date) }
                        }
                    },
            ) {
                val step = pitch.toPx()
                val side = CELL.toPx()
                val radius = CornerRadius(CORNER.toPx())
                for (cell in grid.cells) {
                    val topLeft = Offset(cell.col * step, cell.row * step)
                    val color = if (cell.future) futureColor else colors.getOrElse(cell.level) { colors.first() }
                    drawRoundRect(color, topLeft, Size(side, side), radius)
                    if (cell.date == selected) {
                        drawRoundRect(outline, topLeft, Size(side, side), radius, style = Stroke(1.5.dp.toPx()))
                    }
                }
            }
        }
    }
}
