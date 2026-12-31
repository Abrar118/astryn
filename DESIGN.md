---
name: Astryn
description: A local-first desktop workspace for one engineer's issues, PRs, chat and docs, with stepped matte surfaces, borderless cards, one purple accent and frosted floating menus.
colors:
  astryn-dark-sidebar: "#08090a"
  astryn-dark-background: "#0d0e0f"
  astryn-dark-card: "#1c1d20"
  astryn-dark-popover: "#222327"
  astryn-dark-muted: "#27282c"
  astryn-dark-accent: "#313237"
  astryn-dark-border: "rgb(255 255 255 / 0.055)"
  astryn-dark-foreground: "#f7f8f8"
  astryn-dark-muted-foreground: "#8e939c"
  astryn-dark-primary: "#5e61d2"
  astryn-dark-primary-text: "#a8acf9"
  astryn-dark-primary-foreground: "#ffffff"
  astryn-dark-destructive: "#f06a6a"
  astryn-dark-success: "#4cb782"
  astryn-dark-warning: "#f2994a"
  astryn-dark-info: "#4ea7fc"
  astryn-dark-merged: "#c58af9"
  astryn-light-sidebar: "#e4e6ea"
  astryn-light-background: "#eef0f2"
  astryn-light-card: "#ffffff"
  astryn-light-popover: "#ffffff"
  astryn-light-muted: "#e7e9ed"
  astryn-light-accent: "#e6e8ec"
  astryn-light-border: "rgb(16 18 27 / 0.06)"
  astryn-light-foreground: "#101113"
  astryn-light-muted-foreground: "#555a63"
  astryn-light-primary: "#5e61d2"
  astryn-light-primary-text: "#4a4dbe"
  astryn-light-primary-foreground: "#ffffff"
  astryn-light-destructive: "#c52430"
  astryn-light-success: "#137342"
  astryn-light-warning: "#9b4e08"
  astryn-light-info: "#1760b8"
  astryn-light-merged: "#8e44c7"
typography:
  headline:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "22px"
    fontWeight: 600
    letterSpacing: "-0.02em"
  title:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "15px"
    fontWeight: 600
    letterSpacing: "-0.025em"
  title-sm:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "13px"
    fontWeight: 600
    letterSpacing: "-0.025em"
  numeral-lg:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "32px"
    fontWeight: 300
    lineHeight: 1
    letterSpacing: "-0.02em"
    fontFeature: "\"tnum\""
  numeral-md:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "28px"
    fontWeight: 300
    lineHeight: 1
    letterSpacing: "-0.02em"
    fontFeature: "\"tnum\""
  numeral-sm:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "22px"
    fontWeight: 300
    lineHeight: 1
    letterSpacing: "-0.02em"
    fontFeature: "\"tnum\""
  body:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "0.875rem"
    fontWeight: 400
    lineHeight: 1.43
  body-prose:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 400
    lineHeight: 1.65
  control-label:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "12px"
    fontWeight: 400
  label:
    fontFamily: "Geist Variable, sans-serif"
    fontSize: "11px"
    fontWeight: 500
  mono:
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"
    fontSize: "0.75rem"
    fontWeight: 400
rounded:
  hairline: "1px"
  cell: "2px"
  swatch: "3px"
  mark: "4px"
  sm: "6px"
  md: "8px"
  lg: "10px"
  xl: "12px"
  2xl: "18px"
  full: "9999px"
spacing:
  "1": "4px"
  "1.5": "6px"
  "2": "8px"
  "3": "12px"
  "4": "16px"
  "5": "20px"
  "6": "24px"
components:
  faceplate:
    backgroundColor: "{colors.graphite-card}"
    textColor: "{colors.graphite-foreground}"
    rounded: "{rounded.lg}"
  readout:
    textColor: "{colors.graphite-foreground}"
    typography: "{typography.numeral-md}"
    padding: "14px 20px 12px"
  readout-hover:
    backgroundColor: "{colors.graphite-accent}"
  queue-row:
    textColor: "{colors.graphite-foreground}"
    padding: "12px 16px"
  queue-row-hover:
    backgroundColor: "{colors.graphite-accent}"
  lamp-lit:
    backgroundColor: "{colors.graphite-muted-foreground}"
    rounded: "{rounded.full}"
    size: "8px"
  lamp-alarm:
    backgroundColor: "{colors.graphite-destructive}"
    rounded: "{rounded.full}"
    size: "8px"
  dial-needle:
    backgroundColor: "{colors.graphite-primary}"
    width: "2px"
  button-primary:
    backgroundColor: "{colors.graphite-foreground}"
    textColor: "{colors.graphite-background}"
    typography: "{typography.body}"
    rounded: "{rounded.lg}"
    padding: "0 10px"
    height: "32px"
  button-ghost:
    textColor: "{colors.graphite-foreground}"
    rounded: "{rounded.lg}"
    padding: "0 10px"
    height: "32px"
  button-ghost-hover:
    backgroundColor: "{colors.graphite-accent}"
  input:
    textColor: "{colors.graphite-foreground}"
    rounded: "{rounded.lg}"
    padding: "4px 10px"
    height: "32px"
  tab-strip:
    backgroundColor: "{colors.graphite-sidebar}"
    padding: "6px 8px"
  tab:
    textColor: "{colors.graphite-muted-foreground}"
    rounded: "{rounded.md}"
    padding: "4px 10px"
  tab-hover:
    backgroundColor: "{colors.graphite-sidebar-accent}"
    textColor: "{colors.graphite-foreground}"
  tab-active:
    backgroundColor: "{colors.graphite-card}"
    textColor: "{colors.graphite-foreground}"
  sidebar:
    backgroundColor: "{colors.graphite-sidebar}"
    padding: "8px"
  sidebar-item:
    textColor: "{colors.graphite-muted-foreground}"
    rounded: "{rounded.sm}"
    height: "32px"
    padding: "0 10px"
  sidebar-item-active:
    backgroundColor: "{colors.graphite-card}"
    textColor: "{colors.graphite-foreground}"
  group-tabs:
    backgroundColor: "{colors.graphite-background}"
    padding: "6px 12px"
  group-tab:
    textColor: "{colors.graphite-muted-foreground}"
    rounded: "{rounded.sm}"
    height: "28px"
    padding: "0 10px"
  group-tab-active:
    backgroundColor: "{colors.graphite-accent}"
    textColor: "{colors.graphite-foreground}"
  page-header:
    textColor: "{colors.graphite-foreground}"
    typography: "{typography.headline}"
    padding: "16px 16px 12px"
  setup-row:
    textColor: "{colors.graphite-foreground}"
    typography: "{typography.title-sm}"
    padding: "16px"
  list-row:
    textColor: "{colors.graphite-foreground}"
    padding: "0 16px"
    height: "36px"
  list-row-hover:
    backgroundColor: "{colors.graphite-accent}"
  group-band:
    backgroundColor: "{colors.graphite-background}"
    textColor: "{colors.graphite-foreground}"
    typography: "{typography.title-sm}"
    padding: "8px 16px"
  band-key:
    textColor: "{colors.graphite-muted-foreground}"
    typography: "{typography.control-label}"
    rounded: "{rounded.md}"
    padding: "0 8px"
    height: "28px"
  band-key-hover:
    backgroundColor: "{colors.graphite-accent}"
    textColor: "{colors.graphite-foreground}"
  segment-item:
    textColor: "{colors.graphite-muted-foreground}"
    typography: "{typography.control-label}"
    rounded: "{rounded.md}"
    padding: "0 10px"
    height: "24px"
  segment-item-active:
    backgroundColor: "{colors.graphite-accent}"
    textColor: "{colors.graphite-foreground}"
  slide-switch:
    rounded: "{rounded.full}"
    width: "30px"
    height: "18px"
  slide-switch-on:
    backgroundColor: "{colors.graphite-foreground}"
  heat-cell:
    backgroundColor: "{colors.graphite-muted}"
    rounded: "{rounded.cell}"
    size: "10px"
---

# Design System: Astryn

## Overview

**Creative North Star: "The Instrument Face"**

Astryn uses calm, stepped matte surfaces with borderless cards and one purple accent. The sidebar stays solid on the page tone (`--sidebar`). Content sits on a distinct panel (`--background`). Cards (`--card`) rise above the panel by color step alone, without outlines or shadows. Floating menus, tooltips and popovers use `.glass` for frosted blur over `--overlay-shadow`.

Astryn Dark (`astryn-dark`) and Astryn Light (`astryn-light`) are the defaults and sit first in the theme list. All 13 older themes remain available using the same token contract. Gradients, glows and neon accents are not used.

**Key Characteristics:**
- Two-tone matte shell: darker body for chrome, lighter faceplate for content, stepped by lightness only.
- One shared signal-yellow key per finish, reserved for now, selection and focus.
- Hue means state; Linear workflow and label colors pass through as data.
- Round indicator lamps for state: lit vs unlit ring.
- Lowercase small-sans control legends; light-weight tabular display numerals.
- One faceplate divided into zones and hairline lists; no shadows at rest.
- The same page header, setup row, readout strip and needle on every screen.

## Colors

All themes share the exact same token contract in `src/styles/themes.css`, selected by `data-theme` on `<html>`. Dark themes also carry `.dark`.

### Default Themes
- **Astryn Dark** (`astryn-dark`, default) and **Astryn Light** (`astryn-light`, light default) sit first in the theme list.
- Each uses neutral stepped surfaces and one purple accent.
- `--primary` (`#5e61d2`) fills primary buttons and indicators with white text (`--primary-foreground`).
- `--primary-text` is the higher-contrast purple for text and icons (`#a8acf9` on dark, `#4a4dbe` on light). Every other theme sets `--primary-text` equal to `--primary`.
- `--ring` matches `--primary-text` so keyboard focus stays easy to see.

### Surfaces
- `--sidebar` is the solid page tone behind the left sidebar and tab strip.
- `--background` is the main content panel.
- `--card` steps clearly above `--background` with no border or shadow. On dark themes, `--card` is at least 0.045 OKLCH lightness above `--background`. On light themes, `--background` is a soft grey (about 0.965) and cards are pure white.
- `--popover` is the floating surface for menus and dialogs. On dark themes, it is at least 0.07 OKLCH lightness above `--background`.
- `--muted` and `--secondary` are quiet filled surfaces for inputs, secondary buttons and subtle controls. They sit above `--card` on dark themes and below white cards on light themes.
- `--accent` is the selected or highlighted surface.
- `--glass` is `--popover` at 82% alpha. Floating menus, tooltips and popovers use `.glass` for frosted blur (`blur(24px) saturate(150%)`) with a 1px `--border` edge and `--overlay-shadow`. They fall back to solid `--popover` when backdrop blur is unavailable or reduced transparency is requested. The sidebar stays solid.

### Borders and Spacing
- `--border` is a barely visible hairline: the foreground color at 6% alpha (5.5% white on Astryn Dark, 6% ink on Astryn Light).
- Separate cards, panels and list rows with surface steps, 4–8px spacing and a subtle hover fill instead of hard outlines or divider lines.
- Keep borders only where lines carry meaning: time grids, dependency graphs, resize handles and markdown table cells in `.astryn-prose`.

### State and Contrast
- State colors (`--success`, `--warning`, `--destructive`, `--info`, `--merged`) report status only.
- All text and state colors hold at least 4.5:1 contrast against `--background`, `--card`, `--popover` and `--muted`.
- `--ring` and `--input` hold at least 3:1 contrast.
- All 13 older themes remain available with updated surface steps, 6% hairline borders, `--primary-text` and `--glass`. No gradients or glows are used anywhere.

## Typography

**Display Font:** none (display numerals are Geist at weight 300)
**Body Font:** Geist Variable (with sans-serif)
**Label/Mono Font:** the platform monospace stack (`font-mono`)

**Character:** One neutral grotesque carries everything, as on a faceplate: semibold for headings, light tabular numerals for readings, small lowercase for control legends. Mono is reserved for identifiers.

### Hierarchy
- **Headline** (600, 20px, tracking -0.025em): the page heading on every screen (the Dhaka date on the Dashboard, the week or month on This Week and Calendar), the issue/task title in a panel, the create-modal title field.
- **Numerals** (300, 32px / 28px / 22px, line-height 1, tracking -0.02em, tabular): readings only. 32px for the overdue count, 28px for readouts, 22px for per-day counts on the dial. A count beside a heading (Issues) is a numeral at heading size in muted-foreground.
- **Title** (600, 15px; 13px for secondary panels, group bands and the setup row; tight tracking): section headings ("Needs you", "Integrations").
- **Body** (400, 14px; 500 for queue titles, 13px in dense rows and menu items): rows, settings labels, buttons.
- **Body Prose** (400, 15px, line-height 1.65): issue descriptions, comments, Docs, rendered markdown; scales with the editor font-size setting.
- **Control Label** (400, 12px): legends under readouts and lamps, day names, band keys, segment items, source names, hints.
- **Label** (500, 11px): heatmap legends ("less", "more", month and weekday marks), compact badges and tooltips. 11px is the functional-text floor.
- **Mono** (400, 12px): issue identifiers.

### Named Rules
**The 11px Floor Rule.** No functional text renders below 11px; legends and rows hold 12px where they can. Weight and color, not shrinking, create the quiet tier.

**The Light Numeral Rule.** A reading is a light (300), tabular numeral at 22, 28 or 32px. Never bold a number to make it important; color it destructive if it is an alarm.

**The Lowercase Legend Rule.** Control legends (labels under a reading, lamp names, day and weekday names, band keys, column and category labels, side-column group labels) are lowercase small sans, never uppercase with tracking. Headings, titles and segment items stay sentence case.

## Layout

A full-bleed desktop canvas in the body tone: a slim left sidebar on the body (six places: Today, Inbox, Work, Calendar, Docs, plus Refresh and Settings at the bottom; collapsible to icons with tooltips, and auto-collapsing in narrow windows), an on-demand workspace tab strip per pane (hidden while there is one pane with one tab), an optional two-pane split, and a compact top-of-pane group tab row whenever a place has more than one active screen. Content sits on the faceplate. Spacing follows Tailwind's 4px grid; observed rhythm is 4/6/8px inside controls, 12px between rows and blocks, 16px horizontal inset for headers and rows, 20px horizontal readout padding.

Working screens are full-bleed faceplates, not centred card stacks: a page header, then hairline-divided zones (toolbar, readout strip, list, rail) running edge to edge, with side columns (Settings sections, Tasks spaces, the Calendar's unscheduled rail, the Inbox list) divided by a vertical hairline. Reading and overview screens centre a column instead: Today (max 1200px, 24px side padding), the Docs reader (max 720px, 32px/40px padding), Reports (max 760px), the module picker (max 680px).

Screens reflow by container queries on their own pane width, never the window: the Dashboard at 460/640/900px, Tasks at 560/720/820px (row columns drop, the spaces column narrows), the Calendar at 760px (the rail narrows). Only active, configured sources render numbers; an unconfigured source shows "set up" or the setup row instead of zero. App-wide zoom, icon scale and editor font scale are owner settings and must not be fought with fixed pixel layouts.

### Named Rules
**The Header Inset Rule.** Every page heading is the 20px headline at the 16px horizontal inset, over a hairline, so the title does not jump between screens.

## Elevation & Depth

Flat. Depth comes from the two-tone shell (body darker than faceplate in the dark finishes, greyer than it in the light ones), from one lightness step between background, card and popover, and from 1px hairlines. Nothing in the layout casts a shadow at rest, including the sidebar and tab strip. Shadows appear only on transient overlays, colored by the finish's `--overlay-shadow` (45% black on dark finishes, a 16% tinted ink on light ones).

### Shadow Vocabulary
- **Overlay lift** (`box-shadow: 0 4px 16px var(--overlay-shadow)`): the default lift for menus, dropdowns, popovers and pickers (the shared `Popover`, local-task menus, the slash-command menu).
- **Detached layer** (`box-shadow: 0 8px 24px var(--overlay-shadow)`): layers that leave the page: the issue and PR drawers, the command palette, the create modal and dialogs, a dragged card, the calendar overflow popover.
- **Editor tooltip** (`box-shadow: 0 2px 10px var(--overlay-shadow)`): the inline formatting tooltip only.
- **Lamp bezel** (`box-shadow: inset 0 0 0 1px color-mix(in oklab, black 22%, transparent)`): not elevation; a hairline bezel inside a lit lamp.

### Named Rules
**The No Shadow At Rest Rule.** If it is part of the layout, including the sidebar, group tabs and workspace tab strip, it has no shadow. Only transient overlays lift.

**The Overlay Shadow Rule.** Every lift uses the finish's `--overlay-shadow`, never a literal black or a Tailwind shadow preset.

**The Floating Glass Rule.** Only floating menus, popovers and tooltips use `.glass`. They fall back to solid `--popover` when backdrop blur is unsupported or reduced transparency is on. The sidebar, main content and cards stay solid.

## Shapes

One small, consistent corner from a 10px base radius: 10px for faceplate panels, cards, buttons, inputs, menus, dialogs and segment bezels; 8px for tabs, band keys, segment items, small controls and menu items; 6px for sidebar items, group tabs, dial-day hit areas, chips and timeline bars. Indicator lamps, the needle cap, switches and avatars are full circles. Borders are 1px hairlines; zones are separated by hairline rules, not by separate cards.

Below the scale sit four named micro-radii for marks too small for a 6px corner: **hairline** (1px) caps the needle, rule-like pointers and Linear's priority bars; **cell** (2px) rounds heatmap cells and their legend swatches; **swatch** (3px) rounds a heat week's hit area, legend chips and favicons; **mark** (4px) rounds checkboxes, inline code and link thumbnails. The finish picker's miniature faceplate carries its own 5px corner as a scale drawing; it is not a token.

## Components

### Page Header
The 20px headline at the 16px inset with 16px above and 12px below, over a hairline; actions and the source lamp sit on the right of the same row. Synced screens (PRs, chat) use `SyncHeader`: heading, one lamp with a lowercase status ("connected", "cached · connection not verified", "sync failed · showing cached data", "reading cache") and a ghost refresh key.

### Setup Row
A screen whose source is not connected shows its page header and one row on the faceplate (`components/SetupState.tsx`): an unlit lamp, "Not connected" (13px medium) over the reason (13px muted), and a neutral primary button that fixes it, over a hairline. Never a centred icon tile with a bold title, and never a zero or a loading state that cannot resolve.

### Indicator Lamp (signature primitive)
- **Shape:** 8px circle (6px inside the dial and in CI legends; 7px in band keys).
- **Lit:** `danger`, `warning`, `info`, `success` fill with the state token; `neutral` fills with muted-foreground for a count with no state; all inside the hairline bezel.
- **Off:** a 1px ring in muted-foreground at 70%, no fill: "nothing to report", "not set up", "reading cache", "not generated yet", no priority.
- **Use:** source status, header status, list rows (status and priority), readout legends, empty messages, and repeated small lamps (up to four) to count items on the dial.

### Readout Strip
A row of live counts across a faceplate zone, used on the Dashboard, This Week, PRs and chat: a 28px light numeral (or an underlined "set up" when the source is not connected) over a lowercase 12px legend with its lamp, 14px top and 12px bottom padding, separated by vertical hairlines. Interactive readouts hover to accent; read-only readings (PRs) drop hover and size to their legend; This Week's wrap with clipped edge hairlines.

### Hairline Lists and Group Bands
Lists sit straight on the faceplate: rows at the 16px inset, divided by the border token at 70%, hovering to accent, with no per-row cards. Rows align their columns on one grid (lamp, identifier, title, meta, due, assignee) and drop columns by container width. Groups open with a sticky band: 13px semibold label and a muted count, over a hairline, on the tone of the surface it heads. Lists are keyboard lists (j/k or arrows, Enter).

### Attention Queue (Dashboard)
The ranked list the Dashboard is built around: lamp, lowercase source, mono identifier, 14px medium title, right-aligned detail (destructive when overdue), 12px/16px row padding.

### Dial Scale and the Needle
The Dashboard week reads like a tuning dial: the overdue reading (32px light numeral, destructive when non-zero) left of seven day columns with 22px counts, neutral count lamps, an SVG tick scale and lowercase day legends ("today" semibold). "Today" is marked the same way wherever time runs across the face: one 2px needle in the key, capped by an 8px circle, standing at the start of today on the Dashboard dial, in the Calendar's today cell and on the Tasks timeline. The Dashboard's rises in 600ms (`cubic-bezier(0.16, 1, 0.3, 1)`); reduced motion removes it. One needle per view; nothing else on the face is a key-colored rule except a selection pointer.

### Heatmap
This Week's activity map and the PR contribution year share one convention: 2px-radius square cells, muted for zero, then a ramp from muted into foreground (no hue); lowercase weekday marks "mon", "wed", "fri"; month marks where a month begins; and an 11px "less … more" legend with 10px swatches. Only "today" (a 1.5px key ring) or the selected week (a 2px key pointer beneath it) takes the key.

### View Switchers
- **Band selector** (Tasks views and filters): a row of 28px lowercase 12px keys, each with a 7px lamp. The one selection lights its lamp in the key; a toggle that is on lights it in foreground; unselected keys show an unlit ring. Hover fills accent.
- **Segmented control** (Calendar view, calendar filters, Dependencies): 24px sentence-case items in one 10px input-stroke bezel with 2px padding; the pressed item fills accent at weight 500.

### Slide Switch
Settings and the module picker draw on/off as a 30×18px slide switch on a native checkbox (role, focus and Space kept): off is an input-stroke ring with a muted-foreground knob; on fills foreground with a background-colored knob that slides 12px in 180ms (`cubic-bezier(0.16, 1, 0.3, 1)`). Forced-colors mode maps to system colors. On is never the key.

### Cards / Containers
- **Corner Style:** 12px (`rounded-xl`).
- **Background:** `--card` on top of `--background`.
- **Border and Shadow:** none at rest. Cards stand out by surface step, not outlines.
- **Spacing:** separate sibling rows and cards with 4–8px gaps and a soft hover fill instead of divider lines.
- **Internal Padding:** rows carry their own padding (12px/16px); task cards 10px/12px.

### Buttons
- **Shape:** 8px radius (`rounded-md`); 32px default height.
- **Primary:** purple fill (`bg-primary`) with `text-primary-foreground`.
- **Outline / Secondary:** quiet filled surface (`bg-muted` or `bg-secondary`) with no border; hover shifts to `bg-accent`.
- **Ghost / Destructive / Link:** transparent hover fill for ghost, soft destructive tint for destructive, muted underline for link.
- **Focus:** `focus-visible:ring-2 focus-visible:ring-ring`; invalid state rings in `destructive`.

### Inputs / Fields
- **Style:** 32px tall, 8px radius (`rounded-md`), `border-0`, filled with `bg-muted`.
- **Focus / Error:** `focus-visible:ring-2 focus-visible:ring-ring`; `aria-invalid` rings in `destructive`.

### Overlays
Menus, tooltips and popovers use `.glass` (82% popover color, `blur(24px) saturate(150%)`, 1px `--border` hairline, soft `--overlay-shadow`). They fall back to solid `--popover` when blur is unavailable or reduced transparency is enabled. The sidebar is always solid.

### Navigation and Focus
- **Sidebar:** on the body tone, slim (`176px` expanded, `48px` collapsed to icons with hover/focus tooltips; auto-collapses below `960px`), no shadow. Six places (Today, Inbox, Work, Calendar, Docs, plus Refresh and Settings in the footer separated by a body-tone hairline); places with no active screens are absent. Active place sits on card with foreground text and its icon in the key; inactive places hover to the body accent.
- **Group tab switcher:** compact 28px tab row at the top of a pane on the faceplate over a hairline, shown only when the active place has more than one screen on. WAI-ARIA `tablist`/`tab` with arrow, Home and End keys; the active tab sits on accent with a 2px key rule at its bottom edge.
- **Workspace tab strip:** on the body tone, shown only when split or when a pane holds more than one tab (hidden while there is one pane with one tab). Tabs are 12px text with 14px monochrome icons; inactive tabs are muted and hover to the body's own accent; the active tab sits on the body accent.
- **Side columns:** on the body tone with lowercase group legends; the current item sits on card, others hover to the body accent.
- **Focus:** outline-based. Faceplate controls draw `outline: 2px solid var(--ring)` (inset by 2px inside rows) so focus survives forced-colors mode; the global base sets `outline-ring/50`.
- **Selection and caret:** text selection is the key at 32% under foreground text; carets in inputs, textareas and editors use the key.

## Do's and Don'ts

### Do:
- **Do** reference role tokens (`background`, `card`, `sidebar`, `primary`, `success`...) so every component works in all four finishes unchanged.
- **Do** put chrome on the body tone (`bg-sidebar`, `sidebar-accent`, `sidebar-border`) and content on the faceplate (`background`, `card`).
- **Do** open every screen with the 20px heading at the 16px inset over a hairline, and use `SetupState` when its source is not connected.
- **Do** set lists straight on the faceplate with 70% hairlines, sticky group bands and accent hover.
- **Do** reserve the key for now, selection and focus; one needle, one active item. Fill an "on" switch with foreground.
- **Do** report state with round lamps: lit in a state token or neutral, or an unlit ring when there is nothing to report.
- **Do** set readings as light (300) tabular numerals at 22, 28 or 32px, with lowercase 12px legends.
- **Do** mark today with the needle: 2px key rule, 8px cap.
- **Do** keep heatmaps neutral: muted to foreground, 2px cells, "less … more" legend, lowercase mon/wed/fri.
- **Do** lift menus and popovers with `0 4px 16px var(--overlay-shadow)`, and drawers, dialogs and the palette with `0 8px 24px var(--overlay-shadow)`.
- **Do** show "set up" or the setup row instead of a number for a source that is on but not connected.
- **Do** map priority as Urgent = destructive, High = warning, Medium = info, Low = muted-foreground, None = unlit.
- **Do** render Linear workflow-state and label colors exactly as the API supplies them, and pass local-task status colors through `statusHue()`.
- **Do** keep Linear surfaces Linear-familiar in structure while using this world's tokens.
- **Do** draw focus as a solid outline in the ring color so it survives forced-colors mode.
- **Do** check any new or edited token for 4.5:1 text contrast on background, card, body and muted, and 3:1 for input strokes, status hues and the focus ring, in every finish.

### Don't:
- **Don't** use gradients, glows or neon accents.
- **Don't** add a second accent hue or a per-finish accent; reach for a state token or for neutrals.
- **Don't** let warning or an amber status drift toward yellow; it stays orange.
- **Don't** put shadows on resting panels, rows, the sidebar, group tabs or the tab strip.
- **Don't** color an icon, tab, section or notification type to tell categories apart.
- **Don't** wrap list rows in individual cards or stack separate cards where hairline zones will do.
- **Don't** set legends uppercase with tracking.
- **Don't** show a zero for a source that is not configured.
- **Don't** set functional text below 11px.
- **Don't** hard-code a hex, a finish name or a literal shadow color inside a component.
