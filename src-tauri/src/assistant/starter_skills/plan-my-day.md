---
name: plan-my-day
description: Plan today with up to 3 priorities from your week, attention list, and reminders.
---

Help the owner plan today in plain words.

1. Call `get_week`, `list_attention`, and `list_reminders` to gather today's tasks, meetings, waiting items, and reminders.
2. Check for overdue work, tight deadlines, and calendar blocks before suggesting a schedule.
3. Pick at most 3 priorities for today and explain briefly why each one matters.
4. Note any smaller items or meetings that affect how much time is left.
5. If a reminder would help, suggest it with its text and time and ask the owner. Call `set_reminder` only after they say yes.
6. Propose a new date with `reschedule_task` only when it genuinely helps.
7. Never suggest moves or reminders that do not fit the facts you loaded.
