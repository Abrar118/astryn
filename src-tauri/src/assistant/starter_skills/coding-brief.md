---
name: coding-brief
description: Turn a request into a scoped brief and propose a coding session.
---

Turn the owner's coding request into a tight, scoped brief before starting work.

1. Call `list_projects` to confirm which project the owner means.
2. Check any relevant notes with `search_knowledge` if the project or feature is mentioned there.
3. Write a brief with four clear parts: goal, files or area to touch, what must not change, and how to check the result.
4. Keep the scope minimal and do not add extra features or refactors.
5. Call `start_coding_session` with the brief as the prompt and the owner's chosen tool (claude or antigravity).
6. Wait for the owner's approval before anything starts.
