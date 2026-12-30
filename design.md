# Tyller interface guide

Keep the terminal in view. A person returning to a Space should be able to tell what is running, which decision needs them and what has been verified. Use the same order and meaning in the native app and the paired web workspace at `/app`. A page with fewer permissions must explain the boundary and keep allowed actions available.

Follow [the UI conventions](TYLLER.md#ui-conventions) and [code standards](docs/contributing/code-standards.md). These are design targets and implementation examples. Record measurements separately for the revision under review.

## Visual hierarchy

1. Lead with the task title, question or result. Give the current phase and a genuine blocker more weight than routine activity.
2. Put the agent, provider, model, relevant Space and time next. Keep these readable when controls appear. Use tabular figures for counts and changing times.
3. Keep one clear next action. Put history, paths, logs and additional management commands behind named controls. Preserve all routes to inspect evidence and recover from errors.

Use the existing UI face for prose. The app bundles Inter Variable and JetBrains Mono in [fonts.css](web/src/app/styles/fonts.css). Board and task cards prefer Lato with local sans-serif fallbacks. Use monospace for commands, paths and commit IDs. The shell's `--font-sans` currently resolves to JetBrains Mono. Keep [terminal font selection](web/src/features/theme/resolveTerminalFont.ts) independent. Respect the user's zoom, terminal metrics and theme. Avoid extra font loads.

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
| Destructive base color | `text-destructive` / `--destructive` | #C0392F | #E35D5D |

Board, task cards, questions, evidence and Usage use local aliases of the base colors. The `--status-*` tokens in [theme.css](web/src/app/styles/theme.css) mix the theme's original colors toward black on light surfaces and white on dark surfaces. A theme with only one card variant keeps that variant's contrast direction when the requested mode is missing. These rules leave the terminal palette intact.

- Mark the current step by name and `aria-current="step"`. [TaskSteps](web/src/features/orchestration/TaskFlow.tsx) uses `--status-phase` over muted. Use the same step treatment across Board, Tasks and Coordinator.
- Give an active decision a short attention mark and its question. [Board](web/src/features/orchestration/board/board.css) uses `--status-decision` for the leading edge, label and action fill. The action and count use the workspace background color as their text. Leave an empty queue neutral. [Task controls](web/src/features/orchestration/panel-controls.css) keep the answer number and recommendation opaque on pressed rows.
- Use `--status-failure` for failures, `--status-emerald` for verified counts and `--status-focus` for the local focus line. Keep the action label and fill legible together on hover. Check [contrast estimates](web/src/features/theme/tests/statusColors.test.ts) for Default, Nord, Solarized, Everforest and Catppuccin in both modes, then inspect rendered colors, including custom overrides.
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

[TaskBoard](web/src/features/orchestration/board/TaskBoard.tsx) and [BoardColumn](web/src/features/orchestration/board/BoardColumn.tsx) share a compact header with the Space scope, counts, freshness, Add task, Refresh and Close. Keep Add task visible where permitted. Put Export or import and Clean up under [More actions](web/src/features/orchestration/board/BoardMenus.tsx) according to permissions. Show a single Space once. Keep Backlog, Working, Needs you and Done in order.

Show the current phase on Working cards. The Working count includes unfinished tasks even after a run ends. The header counts active runs. Avoid repeating Running or In progress beside the phase. In Tasks, keep the In progress label unless the current run confirms Running or a more specific state applies. Keep a wait or failure explicit. On a phone, underline and emphasize the selected column. Show pending decisions in other tabs without moving the person. Place suggestions after the visible cards. Match cards by Space and task ID before picking suggestions. Keep the complete ranking for [dismissals](web/src/features/orchestration/taskSuggestions.ts) across column changes. A new task revision, reason or question can make a suggestion relevant again.

Keep a combined task in Execute while its parts have commits but still await integration. Review names the next phase after the integrator reports or a check starts on the verified combined checkout. Passing Review and Test still requires evidence for that result.

[Board and Tasks focus](web/src/app/appWorkNotices.ts) follows the visible rows in the active window. All Spaces can show decisions from several Spaces. Match each one by Space, activation, task number, task revision and open question revision. A column count, hidden page, stale snapshot or offscreen row cannot silence an alert. [Row visibility](web/src/features/orchestration/visibleRows.ts) falls back to measured bounds when intersection observation is unavailable. A paired page manages its own alerts independently of the desktop.

Use “Review options” for an unanswered decision and “Review request” for other requests. Both open the task. A live Board reply can omit the plan and summary. Keep the title and the known question or blocker visible, with the full task accessible from the card.

### Decisions and Coordinator

In [QuestionChoices](web/src/features/orchestration/QuestionChoices.tsx) and [CoordinatorChat](web/src/features/orchestration/CoordinatorChat.tsx), lead with the question and its known impact. Use [View plan and checks](web/src/features/orchestration/coordinator-chat/OwnerQuestion.tsx) to inspect a proposed plan before a response. Show all active options. [OptionList](web/src/ui/option-list.tsx) moves Recommended to a separate line below 21 rem of available width or for labels longer than 36 characters. Keep revision, free input, attachments and retry where supported.

For example, “Include archived rows?” followed by “This changes which records appear in the export” makes the scope clear. “Approve” alone leaves the effect unclear. Opening the options must never grant approval. In the conversation, summarize routine technical updates and keep their details accessible. Keep unresolved questions visible.

**Keep the decision on its original task.** “Start with this plan” requires an explicit choice. “Change the plan” opens “Requested changes”. In [the bell](web/src/features/header/WorkRow.tsx), Tasks and chat, offer approval only with the plan that the host attached to the active approval question. Show the goal directly. Let the person open “View plan and checks” to inspect the work, checks and completion criteria before choosing. After a restart, a saved bell row still opens the task. Offer “Answer” only after the host reads the current question. Restoring the same question must not repeat the alert. The host checks the task revision and plan question revision sent by that button. A replacement question with identical labels is still an ordinary decision. Free text and attachments cannot approve a plan. Older clients without that explicit choice need an updated client to approve. “Other” opens “Your answer”. Keep Back and competing choices unavailable while “Sending answer…” is announced, from the access check through the response. A refusal on the same question returns focus to the answer with its text and valid attachments intact.

If someone sends “Wait for QA” to “Ship?” on revision 3 and “Archive instead?” arrives on revision 4 during the access check, cancel the earlier send. The new question opens without the old text or images. When another device answers first or the question changes, show [Earlier answer draft](web/src/features/orchestration/coordinator-chat/AnswerDrafts.tsx) with the original task number and question revision. Offer “Copy draft” and “Discard draft” on that task. Keep both actions keyboard accessible and check their touch areas at phone widths.

[Tracked as](web/src/features/orchestration/coordinator-chat/TaskTracking.tsx) uses the successful automatic tracking receipt for that turn. Open the task only in the matching session with a current card. A similar title or a manual card supplies no link. A starting worker still needs a result.

**Explain uncertain delivery.** [Task comments](web/src/features/orchestration/coordinator-chat/TaskComposer.tsx) announce “Sending comment…”. If the receipt is missing or does not match, show “Delivery uncertain”. Check activity before using Send again on the unchanged comment. In chat, check history before choosing “Retry message”. Never send on reopening the panel or reloading the document. An accepted answer identifies the task and question revision. A direct change such as closing a question can settle without a turn. An accepted comment identifies the task and original request. After a host restart, the same sender can recover that receipt for the same content in the same Space, activation and generation while the journal retains it. A receipt clears only the submitted version, even when another editor has typed identical words since then.

For eligible plain text, [retry metadata](web/src/features/orchestration/coordinator-chat/draftReceipt.ts) stays with the draft on this desktop or in the paired web tab. An uncertain comment keeps the generation and model choice revision it had at Send, even with the editor still open. Repeated clicks must never move it to a replacement context. Reuse the original request ID only for the same message and destination. If the original context is unavailable, disable retry and offer “Discard draft”. The person can select the remaining text before discarding it. Never reconstruct a missing attachment or quote from the visible text. Keep likely credentials out of storage. Recovery across reloads depends on writable storage.

Keep chat, comment and answer [drafts](web/src/features/orchestration/coordinator-chat/draftStorage.ts) with the same paired device, tab and permissions. The host’s tab label includes the device ID. Two devices named “Phone” have different labels. A new grant revision starts with separate drafts. Reloading the same tab with the same grant may restore safe text and a pending request even when the document and session IDs change. Keep those temporary IDs out of draft storage. Leave older web drafts whose owner is unknown untouched and out of the editor.

### Conversations and grouped questions

Below 30 rem of [Coordinator header](web/src/features/orchestration/CoordinatorChat.tsx) width, group the Space name with [Checks and other counts](web/src/features/orchestration/coordinator-chat/FollowUps.tsx). Put Conversations, Needs you, Search, Tasks and Chat settings on the next line. Allow more lines for longer labels. Keep the counts and settings in separate 44 px touch targets. Use the same layout in a narrow desktop split.

Keep [Conversations](web/src/features/orchestration/coordinator-chat/ChatSwitcher.tsx) in the Coordinator header. Use numbered chat labels, the current indicator, Home and the actual working or queued state. Let a viewer switch and inspect history. Show creation, Home and handoff controls only with management permission on an active chat. **Make this Home** changes the initial destination. **Hand off and archive…** asks for an active destination, leaves completed history readable and moves open work and future replies. Preserve the original permissions. A stale list requires a refresh before another manual choice.

Use one [group](web/src/features/orchestration/coordinator-chat/QuestionGroup.tsx) per pending decision in the owning chat and on its task. Lead with the heading and remaining count. Keep impact, recommendation and selection distinct. Show **Other** when a written alternative is allowed. Use wrapping choices and a separate **Send answer** for each question. Keep single-line controls at 28 px on desktop and allow taller rows for wrapped text. Reserve at least 44 px per touch target. Enter in a text field leaves the choice open. Preserve focus and unfinished text in unaffected rows. Show **Copy draft** and **Discard draft** for a superseded draft. An unchanged row can follow a handoff. The last answer resumes the task once. The bell opens the grouped task without a second answer form.

Keep one [Space work disclosure](web/src/features/orchestration/coordinator-chat/WorkSummary.tsx) in Coordinator, including when there are no reminders. Use the current snapshot to show open tasks, unanswered questions and active waits. Open each task by number in its Space. Checks can act on tasks across conversations.

For a personal answer in [Activity](web/src/features/orchestration/TaskActivity.tsx), match the recorded ID, question and answer to a saved row. Show the question above the written answer or one bullet per choice in the recorded order. Keep the original text for unmatched history, comments and change requests.

In [Activity](web/src/features/orchestration/TaskActivity.tsx), **Open message** opens [the original](web/src/features/orchestration/coordinator-chat/TaskEvidenceMessage.tsx) in a dialog. Keep the current chat, task and composer intact. Resolve the original conversation, message and image count before fetching images. Return focus to the link on close. A missing, stale or inaccessible source needs a clear explanation. Never search by matching text or date.

### Conversation history and recovery

A Space has one journal and up to 128 conversations including archives. Opening a chat starts no model. The [turn runner](src-tauri/src/modules/workspace_state/coordinator_bot/runner/parallel.rs) can run two replies in different chats. Each chat starts one reply at a time, in arrival order. The earliest eligible waiting message takes a free slot. Use **Conversations** to see which chats are working, stop a specific reply or cancel a numbered queued message. Keep the usual **Stop** action on the current reply. A viewer without Stop permission sees progress only.

**Hand off and archive…** moves unfinished turns and queued messages to the chosen chat. If both chats are busy, let both existing replies finish independently. Identify each Stop action by its source chat. Start the combined queue in acceptance order once both replies finish. Preserve each sender’s permissions and the history available at launch. Keep earlier results, attachments and unsent drafts in the read-only source. Moving Home alone changes where the next visit starts.

Engine settings, memory and automatic turn limits belong to the Space. A pending model choice applies to later sends. The approved engine preview belongs to the next eligible message in the chat where it was reviewed. Other chats can send first. Cancelling in the queue preserves that choice. A confirmed failure before the prompt also preserves the choice, including an unchecked **Include memory**. The next eligible manual message from the same session can use this approval. A second manual message already in the queue can run even when the first fails. The failed message is never retried automatically. Reconstruct the approved window from the original journal boundary and check the activation, identity, policy and memory again. Keep only coordinates and fingerprints in the private handover marker. If delivery is uncertain, retire the preview and show the interruption. Check the result before deciding whether to continue with current notes. A changed preview stops delivery. Review the settings before sending again. Clearing or archiving the originating chat retires the preview.

In both [agent review dialogs](web/src/features/orchestration/coordinator-chat/Engine.tsx), **Show context** opens and closes a native disclosure. Keep its arrow and entire label in one touch row of at least 44 px. Leave a gap before **Confirm switch** or **Confirm context** and **Cancel**, each with its own 44 px touch target. Long previews scroll inside the disclosure. Only explicit confirmation approves the choice.

When a page reload, a new session or a different device changes the caller, keep an unused approval with its original owner. In that chat, hold new sends from the other session before recording a message. Show **Review context** beside the active agent even if it is the only launcher. Require permission to manage and send, plus terminal input for Full access. Open a fresh preview with **Start without prior context** selected and **Include memory** unchecked. Check **Show context** before choosing **Confirm context**. **Cancel** keeps the draft, history and original approval. Only the most recent valid preview can replace that approval. Ask the user to send the new message explicitly.

Wait for running and queued work to settle before switching agents or using `/clear`. A clear starts a fresh context in the selected chat and keeps tasks, waits and saved notes. When two replies stop during a restart, inspect the history and Tasks for each interrupted reply. Check whether its actions already ran. Choose **Continue** separately for each one, including after a handoff. This resumes the same turn and preserves its receipts. After a deletion or a move across a clear, use the filtered original goal and outstanding operations without mixing in the newer transcript. Resolve pending interruptions in this chat before clearing it and across the Space before switching agents.

If a reply cannot continue, show [**End reply #…**](web/src/features/orchestration/coordinator-chat/ConversationLog.tsx) below the log for each outstanding decision. Require current permission to send, manage and stop, plus terminal input for Full access. Check Tasks and history first. Use **Conversations** to cancel each queued message in that chat before ending a reply. Cancelled text remains in history. **End without retrying** records the decision, leaves the status and receipts of uncertain actions intact and keeps task status unchanged. Repeat in each affected chat, then select an available agent. Use **Review context** and **Confirm switch** before sending a new message. For a fresh start select **Start without prior context** and clear **Include memory**.

The [bell](web/src/app/appWorkNotices.ts) keeps the latest result per originating chat. Equal titles and a shared destination after handoff can still yield separate rows. The host locates the current destination by the turn’s journal position. A paired page opens that Space locally. A ready desktop window validates the forwarded row and opens it. If a newly opened window is still loading, choose the result again from its bell. Task decisions follow their task and revision.

Keep [Agent alerts](web/src/features/header/AgentAlerts.tsx) below the notification list. Use the full popover foreground for the label and count at 12 px. Keep the row 28 px high on desktop and at least 44 px on phones and coarse pointers.

Opening the bell marks all accessible history read at delivery, including results that arrived while the open request was in transit. Viewing a chat settles routine results delivered to that chat and activation through the visible revision. An interim Home view while locating a reply settles nothing. If lookup fails, retry the notification or choose **Stay here** to use the displayed chat. Automatic acknowledgements on `/app` identify the exact result so a late acknowledgement cannot close its replacement. Use **Dismiss notification** to close just the displayed version. A changed destination, activation, result or decision requires a new click. If a notification expires before its chat mounts, normal focus resumes in the chat actually displayed. Reload older paired pages to use that action for work results. The bell is shared across devices.

[Forget](web/src/features/orchestration/coordinator-chat/MemoryEditor.tsx) filters future Coordinator copies across conversations in this Space after a note is deleted and saved. It matches a contiguous sequence of whole words regardless of case and separators. It cannot remove a paraphrase, image contents or a message already sent to a model. Owner records stay readable. Skipping notes for one engine handover preserves them.

Older unaddressed chat messages belong to the initial chat. Task actions follow their task. Update the client to write after the initial chat is archived or to answer a group. Keep the unsupported action unavailable when an older host supplies no capability or source.

Before first using parallel replies, finish queued and deferred work, resolve grouped decisions, close Tyller and back up the entire workspace state together. Include task files, journal, attachments, wake state and memory files. Earlier readers may reject interleaved running turns even after both replies finish. They may discard question rows, combine histories or ignore end decisions, clear markers and Forget filters. To roll back, preserve a separate copy of the current state and restore the matched pre-upgrade backup with its app version. Later work remains in the newer copy.

### Checks and waits

Open **Checks** beside the Space name in narrow panels or below it in wider panels in Coordinator on desktop or in `/app`. [Checks and waits](web/src/features/orchestration/TaskPullRequest.tsx) shows the current repository, whether local PR reads are available, the last successful read and the number of active waits. Opening it checks local configuration and permissions only. When the repository is unverified, offer **Refresh** if the local reader is available. Show **Check once** only after the repository matches. A local reader receives no GitHub events. On an older host, keep the pull request count, manual Refresh and reminders. A viewer can inspect results without action buttons.

- **Refresh** reads the selected PR now. Match each current task link to its repository and number. Combine equivalent links within a task. Mark matching PRs Required and other repositories Reference only. Show the state, checks, short head and successful read time together. A failed read leaves the last successful result marked Out of date. A missing reading or unknown checks cannot prove success. Automatic completion requires every required PR to merge, even when CI passed or another PR merged. A closed PR without a merge still needs attention. Recheck the combined checkout after reading the PRs. After manual completion, keep **Refresh** available for linked PRs last seen as open or draft. Update the cleanup decision without reopening the task or offering a new wait.
- Choose **Deadline in** (15 minutes, 1 hour or 24 hours). **Check once** schedules a local read of one verified PR at that deadline. **Wait for change** reports the next change to the selected task or the deadline, whichever comes first. A change exactly at the deadline counts, including a rename or a cleared note. The task retains the times of up to 80 prior revisions for recovery. **Task to watch** keeps its selection when tasks move. If the selected task disappears, choose another task before scheduling. **Remind me** sends a human reminder only. Keep an existing reminder even when its text matches a PR that later merges.
- [Active waits](web/src/features/orchestration/WaitList.tsx) names the task, PR when relevant, local due time and any scheduled retry. **Cancel** targets just that wait. The host runs the check. The result follows the task to its current chat in this Space, including after a handoff. Expand **Recent results** to inspect outcomes without an interruption. “PR read” confirms a reading only. A read can retry after one minute and then five minutes. A missed deadline resumes on reopening. The UI receives these updates even when the chat has no new message.
- Let actions wrap on narrow screens. Keep task selection and deadline available from the keyboard. Escape closes the open choice list first, then the panel and returns focus to Checks. Changing Space, activation, repository or conversation generation discards the old panel and its late replies. Keep pending buttons and feedback with their original task revision and link or selected task. Match cancellation to its original wait and suppress confirmation when another result wins. An uncertain retry in the same panel retains the request and deadline for the same task revision and choice.

### Results and retained worktrees

Keep lifecycle, verification and cleanup separate in [TaskFlow](web/src/features/orchestration/TaskFlow.tsx), [TaskDetail](web/src/features/orchestration/TaskDetail.tsx) and [worktreeCard](web/src/features/orchestration/worktreeCard.ts). Show the result first, then review and test evidence for the relevant revision or combined result. Preserve failures, missing or stale checks and explicit policy exceptions. Display counts only when supplied. Keep history, paths and the reason for retention available.

[TaskEvidence](web/src/features/orchestration/TaskEvidence.tsx) also works without phases. Keep the policy, review and tests distinct. Show “Untested” or “Not applicable” for those explicit outcomes. Use “Tests not checked” when no test result is available. Under the “Tests” heading in View evidence, use “Not checked”. A host verdict without counts on a regular Board task may read “Tests passed” in neutral text. Reserve emerald emphasis for a nonzero passing count with no contrary review. Combined results require a passing review for that emphasis. A current failure takes precedence over a previous passing summary, including inside View evidence.

Use “Last known result” when a Board reply is no longer fresh. Show “Previous tests no longer current” or “Previous review no longer current” only when a later revision of the same combined task in the same Space loses previously observed evidence. An incomplete reply at the same revision cannot establish withdrawal. Reset that history on a change of Space or task number, a revision rollback, or different known creation times. Keep the last known creation time when a reply omits it. A replacement with no evidence reads “Tests not checked”, even if it reuses the previous number.

For a completed task with no checks and a retained worktree, use separate labels such as “Done”, “Tests not checked” and “Worktree retained”. [TaskCheckout](web/src/features/orchestration/TaskCheckout.tsx) identifies the owning task. Describe cleanup history in the past tense. If another task blocks cleanup, identify it explicitly.

### Terminal

Keep the sidebar, main tabs, card tabs, split proportions and configured `--pane-radius`. [AppPanes](web/src/app/AppPanes.tsx) shares [tab names](web/src/features/tabs/groupStrip.ts) across the cards of one main tab. Preserve manual names exactly, even when identical. Agent-managed titles follow the agent. Distinguish automatic duplicates with short folder context or an explicit shell executable, for example `api/src` and `ui/src`. For remaining collisions, main tabs keep stable sequence numbers and card tabs use tab IDs such as `home #7` and `home #9`. Never expand an automatic label into a full path or command line. Keep private context out of the label and its tooltip. Keep generated suffixes out of rename input.

[TabBar](web/src/features/tabs/TabBar.tsx) keeps an accessible name and selection per strip. [Pane styles](web/src/features/panes/panes.css) emphasize the current frame and selected title. Preserve focus and terminal geometry while badges, activity and titles change. Reuse the existing pane and canvas across focus changes.

On phones below 40 rem, keep the [app header](web/src/features/header/Header.tsx) at 44 px. Reserve at least 44 × 44 px for Spaces, Board and Coordinator by tightening the gaps around the tab strip.

The card tab bar reserves 29 px on desktop and 45 px in phone layout, including the 1 px divider. Verify that 44 px phone controls remain reachable and compare terminal rows with the previous 29 px bar. Check the space beside Space and Coordinator when the main strip has less than 92 px available.

### Usage

[QuotaRow](web/src/features/agents/usage/QuotaRow.tsx) measures the fraction **used** for each window. Align window, fill, percentage and reset time. [usedTone](web/src/features/agents/usage/usageDisplay.ts) applies amber to the fill and percentage from 80% up to 90%. At 90% and above, both use the local destructive color, including when the bar is full at 100%. Check the fill against the track and the digits against the panel. A green full bar beside a red percentage sends conflicting signals.

Keep “Status limited” distinct from “Limit reached”. The account state controls that label. Preserve the age, reset and unavailable-data explanation. Offer a switch only when supported, authorized and backed by a recent reading with room. Wait for the person's choice and explain that running workers keep their accounts.

## Visual review checklist

Use the same revision and comparable sample state across the native desktop and `/app`. Record viewport, theme, zoom, input method and whether the phone is emulated or physical. Separate observed results from targets.

- [ ] Check desktop, 360 px wide and 390 × 844 in light and dark themes. Repeat with larger text, zoom and reduced motion. Verify contrast, edges, focus return and touch areas.
- [ ] Compare one Space and multiple Spaces, zero and active decisions, long titles and long choices. At 390 × 844, normal scale, one Space and Working selected, aim for the first active card near 145 CSS px from the viewport top. Measure its top edge at initial scroll. Treat this as a target, never a reason to clip text or hide errors.
- [ ] Hold a send while changing questions, then simulate an answer on another device. Check Back, focus return, copy and discard. Reload after a lost receipt and check that only an explicit retry reuses the request.
- [ ] Switch between two chats with equal task titles and separate drafts. Hand off a partially answered group, finish it from another device, then open an archived image in Activity. Check the remaining count, final destination, focus return and draft isolation. Repeat after an engine change and with a read-only client.
- [ ] Test denied actions, stale and missing evidence, failed checks and a completed task with a retained worktree. Open the details using only the keyboard.
- [ ] Split into three cards, give several terminals the same folder and rename two identically. Reorder, switch by keyboard, maximize and restore. Compare terminal rectangles, rows and columns across activity changes. Watch for extra redraws and loss of input focus.
- [ ] Compare normal, near-limit, full and missing quota windows, including different windows on one account. Verify account labels, the permitted switch action and the read-only state. Check both sides of the 80% and 90% thresholds and a full window at 100%.
