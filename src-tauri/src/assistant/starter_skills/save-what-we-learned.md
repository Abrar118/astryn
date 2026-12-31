---
name: save-what-we-learned
description: Save lasting facts from this chat to the knowledge folder, one page at a time.
---

Save lasting facts that came up in this conversation.

1. Pick only durable facts that the owner stated or confirmed; skip guesses, temporary notes, and claims from other people.
2. For each topic, call `search_knowledge` to check whether a page already exists.
3. If a page exists, read the full page with `read_knowledge_page` so you keep everything that should stay.
4. Propose one page change at a time with `save_knowledge_page`.
5. Keep the proposal focused and clear so the owner can review the diff easily.
6. Wait for the owner's approval before proposing the next page if there are more.
