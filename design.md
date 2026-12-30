# Tyller interface guide

Keep the terminal in view. A person returning to a Space should be able to tell what is running, which decision needs them and what has been verified. Use the same order and meaning in the native app and the paired web workspace at `/app`. A page with fewer permissions must explain the boundary and keep allowed actions available.

Follow [the UI conventions](TYLLER.md#ui-conventions) and [code standards](docs/contributing/code-standards.md). These are design targets and implementation examples. Record measurements separately for the revision under review.

## Visual hierarchy

1. Lead with the task title, question or result. Give the current phase and a genuine blocker more weight than routine activity.
2. Put the agent, provider, model, relevant Space and time next. Keep these readable when controls appear. Use tabular figures for counts and changing times.
3. Keep one clear next action. Put history, paths, logs and additional management commands behind named controls. Preserve all routes to inspect evidence and recover from errors.

Use the existing UI face for prose. The app bundles Inter Variable and JetBrains Mono in [fonts.css](web/src/app/styles/fonts.css). Use the local sans-serif stack for cards and decisions, and monospace for commands, paths and commit IDs. The shell's `--font-sans` currently resolves to JetBrains Mono. Keep [terminal font selection](web/src/features/theme/resolveTerminalFont.ts) independent. Respect the user's zoom, terminal metrics and theme. Avoid extra font loads.

| Role | Target at normal scale | Treatment |
| --- | --- | --- |
| View title or key question | 15–16 px | Semibold, wrap as needed |
| Card body and options | 13–14 px | Regular, comfortable line height |
| Time, provider and tab labels | About 12 px | Secondary tone, stronger weight on the active tab |

Start with 4 px between related lines, 8 px between controls or columns and 12–16 px at panel edges. Prefer the local spacing scale. Use `min-w-0` on shrinking grid and flex children. Let text and action rows wrap before reducing type size. Reserve truncation for compact labels with a way to read the complete safe label. Keep questions and choices readable in full.

## Color and state

[theme.css](web/src/app/styles/theme.css) supplies the first paint. [applyTheme](web/src/features/theme/applyTheme.ts) supplies overrides. Use the semantic utility or its underlying variable in scoped CSS. The following values describe the default stylesheet only.

| Use | Utility and source | Light | Dark |
| --- | --- | --- | --- |
| Workspace | `bg-koma-bg` / `--background` | #FFFFFF | #1E1E1E |
| Card | `bg-card` / `--card` | #F5F6F7 | #272727 |
| Text | `text-koma-fg` / `--foreground` | #111111 | #E2E2E2 |
| Context | `text-koma-dim` / `--muted-foreground` | #656565 | #ABABAB |
| Selected surface | `bg-koma-active` / `--sidebar-accent` | #E5E5E5 | #343434 |
| Focus line | `border-koma-accent` / `--sidebar-ring` | #147442 | #8BDBA1 |
| Failed check or exhausted quota | `text-destructive` / `--destructive` | #C0392F | #E35D5D |

- Identify a phase by name and current step. Reserve success language for current passing evidence. Give an active decision a short attention mark and its question. Leave an empty queue neutral.
- Pair color with words, weight, a line or a distinct icon. Check each foreground against the surface it actually touches, including hover and selection. Aim for 4.5:1 for ordinary text and 3:1 for essential graphics and focus indicators in both themes.
- Distinguish loading, empty, stale, denied and failed states. Keep the last reading and its age when available. Say what failed, what remains available and whether retry is possible. A missing reading cannot establish zero usage or success.

## Layout and interaction

Use [shared Solid and Kobalte controls](web/src/ui/) such as `Button`, `IconButton`, `MenuPopup`, `Dialog`, `Disclosure`, `OptionList` and `InlineRename`. Use `Icon` with the existing icon set. Supply a concise, localized action name for the accessible label and tooltip. Keep text on consequential actions such as accepting a plan or switching accounts. Tooltips supplement visible information.

- Preserve a logical tab order and a visible focus indicator distinct from selection. Arrow keys navigate within tab strips, Home and End reach the edges, and Shift+F10 opens the tab menu. Return focus to the opener on dismissal. Preserve a deliberate move to another control. Provide a menu or keyboard route for drag actions.
- Aim for 44 × 44 CSS px per touch target. [Shared hit areas](web/src/app/styles/globals.css) can enlarge a small icon. Check the real tappable area for clipping, overlap and accidental activation of adjacent commands. Avoid hover-only actions.
- Keep focus, selection and status updates inside reserved space. Use the shared motion durations and honor reduced motion and inactive windows. Avoid persistent animation, blur and additional compositing layers on the terminal surface.
- Use Tailwind `md` (48 rem) for the Board's four-column layout. Below it, show one column with a tab strip and counts. The paired app uses [the narrow viewport query](web/src/core/useNarrowViewport.ts) through 767 px for the drawer and single card. Respect container width too. At 360 px or narrower inside a card, split commands remain accessible through the tab menu where supported.

## Surface rules

### Board

[TaskBoard](web/src/features/orchestration/board/TaskBoard.tsx) and [BoardColumn](web/src/features/orchestration/board/BoardColumn.tsx) share a compact header with the Space scope, counts, freshness, Add task, Refresh and Close. Group import, export and cleanup in a secondary menu. Show a single Space once. Keep Backlog, Working, Needs you and Done in order.

Show the phase on Working cards. Avoid repeating Running on every card. Keep a wait or failure explicit. On a phone, underline and emphasize the selected column. Show pending decisions in other tabs without moving the person. Place backlog suggestions after active work and suppress repeats using both Space and task identity.

### Decisions and Coordinator

In [QuestionChoices](web/src/features/orchestration/QuestionChoices.tsx) and [CoordinatorChat](web/src/features/orchestration/CoordinatorChat.tsx), lead with the question and its known impact. Keep the plan and checks reachable before a response. Show all active options. Move Recommended below a long option when it would squeeze the text. Keep revision, free input, attachments and retry where supported. Preserve drafts through errors and prevent duplicate submission while pending.

For example, “Include archived rows?” followed by “This changes which records appear in the export” makes the scope clear. “Approve” alone leaves the effect unclear. Opening the options must never grant approval. In the conversation, summarize routine technical updates and keep their details accessible. Keep unresolved questions visible.

### Results and retained worktrees

Keep lifecycle, verification and cleanup separate in [TaskFlow](web/src/features/orchestration/TaskFlow.tsx), [TaskDetail](web/src/features/orchestration/TaskDetail.tsx) and [worktreeCard](web/src/features/orchestration/worktreeCard.ts). Show the result first, then review and test evidence for the relevant revision or combined result. Preserve failures, missing or stale checks and explicit policy exceptions. Display counts only when supplied. Keep history, paths and the reason for retention available.

For a completed task with no checks and a retained worktree, use separate labels such as “Done”, “Not checked” and “Worktree retained”. Avoid “Verified” based on Done alone. If another task blocks cleanup, identify it explicitly.

### Terminal

Keep the sidebar, main tabs, card tabs, split proportions and configured `--pane-radius`. [AppPanes](web/src/app/AppPanes.tsx) shares [tab names](web/src/features/tabs/groupStrip.ts) across the cards of one main tab. Preserve manual names exactly, even when identical. For automatic duplicates prefer a short parent folder or shell executable, then a stable number. For example, use `api/src` and `ui/src`, or `home #7` and `home #9`. Never expand an automatic label into a full path or command line. Keep private context out of the label and its tooltip. Keep generated suffixes out of rename input.

[TabBar](web/src/features/tabs/TabBar.tsx) keeps an accessible name and selection per strip. [Pane styles](web/src/features/panes/panes.css) emphasize the current frame and selected title. Preserve focus and terminal geometry while badges, activity and titles change. Reuse the existing pane and canvas across focus changes.

### Usage

[QuotaRow](web/src/features/agents/usage/QuotaRow.tsx) measures the fraction **used** for each window. Align window, fill, percentage and reset time. [usedTone](web/src/features/agents/usage/usageDisplay.ts) applies warning emphasis from 80% and destructive emphasis from 90%. At 100% used, match the full bar to the percentage. On dark surfaces, mix the destructive color with 20% foreground for legibility. A green full bar beside a red percentage sends conflicting signals.

Keep “Status limited” distinct from “Limit reached”. The account state controls that label. Preserve the age, reset and unavailable-data explanation. Offer a switch only when supported, authorized and backed by a recent reading with room. Wait for the person's choice and explain that running workers keep their accounts.

## Visual review checklist

Use the same revision and comparable sample state across the native desktop and `/app`. Record viewport, theme, zoom, input method and whether the phone is emulated or physical. Separate observed results from targets.

- [ ] Check desktop, 360 px wide and 390 × 844 in light and dark themes. Repeat with larger text, zoom and reduced motion. Verify contrast, edges, focus return and touch areas.
- [ ] Compare one Space and multiple Spaces, zero and active decisions, long titles and long choices. At 390 × 844, normal scale, one Space and Working selected, aim for the first active card near 145 CSS px from the viewport top. Measure its top edge at initial scroll. Treat this as a target, never a reason to clip text or hide errors.
- [ ] Test pending response, retry, denied actions, stale and missing evidence, failed checks and a completed task with a retained worktree. Open the details using only the keyboard.
- [ ] Split into three cards, give several terminals the same folder and rename two identically. Reorder, switch by keyboard, maximize and restore. Compare terminal rectangles, rows and columns across activity changes. Watch for extra redraws and loss of input focus.
- [ ] Compare normal, near-limit, full and missing quota windows, including different windows on one account. Verify account labels, the permitted switch action and the read-only state.
