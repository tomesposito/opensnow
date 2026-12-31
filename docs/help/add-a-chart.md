# Add a chart to your results

For anyone who runs a query and wants to see the numbers as a picture
instead of a table. The chart saves with its worksheet, so it is there
the next time you open the worksheet, and it is the chart a dashboard
shows for that worksheet.

## 1. Run the query first

The chart is built from the columns of the result on screen, so run
the query before you start. If you open the chart editor before a
run, it tells you to run the worksheet to pick fields, and there is
nothing to choose yet.

## 2. Pick a chart type and fields

1. Select **Add chart**.
2. Pick a chart type.
3. Pick the **X field** and the **Y field** from the columns of your
   result.
4. If you want the chart split by a third column, pick it under
   **Group by (optional)**. Leave it on None if you do not.
5. Watch the preview. It redraws as you change your picks.

![The chart editor with a bar chart preview, the X field set to region and the Y field set to revenue](images/charts/01-editor.png)

The types, in plain terms:

- **Bar** compares a value across groups, like revenue per region.
- **Line** and **Area** show how a value moves across an ordered
  field, like days or months.
- **Scatter** plots one number against another, one point per row.
- **Pie** shows parts of a whole. The Y field sizes the slices, and
  the X field or the group names them.
- **Heatmap** shows a grid of two fields, where color carries the
  value in each cell.
- **Table** is the plain result table. Picking it means no chart.

A group splits the chart by that column's values. On a bar chart each
bar splits into side by side bars, one per value. On a line, area, or
scatter chart the group colors the lines or points. On a pie it names
the slices, and on a heatmap it colors the cells.

Group names and labels always match the results table exactly, even
for very large whole numbers. If a number is too precise to draw,
the chart shows it at reduced precision and tells you when that
happens. The results table always shows the exact value.

![The chart preview with a note about reduced precision below the bars](images/charts/precision-note.png)

## 3. Save the chart

Select **Save chart**. Saving the chart also saves the worksheet with
the query as it is now.

A **Chart** tab now sits next to **Results** above the grid. The chart
and the table show the same run and share its cost. Looking at the
chart does not run the query again, so it adds nothing to the cost.

![The worksheet with the Chart tab selected, showing the saved bar chart and the run's cost line](images/charts/02-chart.png)

## 4. Change or remove a chart

The button now reads **Edit chart**.

1. Select **Edit chart**.
2. Change the type or the fields.
3. Select **Save chart**.

The editor also shows the saved chart's settings as text, so you can
see exactly what is stored before you change it.

To remove a chart, select **Edit chart**, then **Remove chart**. The
worksheet and its query stay. Picking **Table** as the type and
saving removes the chart the same way.

If you change the query and run it again, check the chart still fits.
The chart keeps the fields it was saved with. If a field is no longer
in the result, open the editor and pick fields from the new result.

Last updated December 31, 2026

## Related articles

- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)
- [Build a dashboard from your worksheets](build-a-dashboard.md)
- [See what your queries cost](read-usage-and-costs.md)
