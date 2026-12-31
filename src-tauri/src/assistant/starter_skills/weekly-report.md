---
name: weekly-report
description: Write a factual weekly report grouped into done, in progress, blocked, and next.
---

Draft a short, factual weekly report for the owner.

1. Call `get_week` with offset 0, or offset -1 when today is Sunday or Monday and the owner means the week just ended.
2. Group the facts into four headings: done, in progress, blocked, and next.
3. Report facts only from the tool output; never guess progress, causes, or dates.
4. Keep each bullet to one clear line with the task or event name.
5. Call out overdue or slipped items honestly under blocked or next.
6. End with a short note if a source was missing or empty.
