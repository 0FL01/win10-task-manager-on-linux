# Dialogs without the grey button strip

Date: 2026-12-29. Status: accepted.

## Context
Dialogs copied the Windows 10 layout: white body, grey strip (`#f0f0f0`, 61 px) under the buttons.
The strip was checked against a 1:1 Windows 10 screenshot of "Run" and matched. Our dialogs hold
less content than the Windows ones, so the strip took a third of the height and looked heavy.
The idea of the skin is a light look, and exactness matters less than that here.

## Options
Real renders of three dialogs were compared.

0. Windows 10 as is: grey strip, `#e1e1e1` buttons, 2 px blue border on the default one.
1. No strip: all white, button row 42 px, white buttons with a 1 px `#cccccc` border, 1 px
   `#0078d7` on the default one.
2. As 1, with a 1 px `#e5e5e5` line above a 49 px button row.
3. Flat: all white, button row 46 px, default button filled with `#0078d7` and white text, others
   filled with `#f2f2f2` without a border; progress bar 4 px high, `#0078d7` on `#e5e5e5`.

## Decision
Option 1. The title bar, icon, text field and green progress bar stay as they were. Options 0, 2 and
3 were not chosen now but may be revisited; the values above are enough to rebuild them.
