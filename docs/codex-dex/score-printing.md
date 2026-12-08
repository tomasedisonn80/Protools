# Print a configured score

Set the title, composer, bars per system, paper size, orientation, margins, and staff sizing in **File → Score Setup**. On the desktop, choose **File → Print Score**. The dialog shows the printed parts in session order and previews each page. Use **Previous page** and **Next page** to review the measure ranges.

**Print** submits all pages in order to the built-in **Print to PDF** destination. Choose the PDF filename in the desktop picker. **Cancel**, Escape, or canceling the picker leaves the destination untouched. Automatic paper uses A4 for this print workflow. If the requested staff height or margins keep even one system from fitting, adjust them in Score Setup.

The print job uses the same engraving as the preview and emits a paginated grayscale PDF at 200 dpi. This workflow verifies a virtual destination, not submission to physical printers. The headless `file.print_score` command and the browser's existing SVG export are unchanged.
