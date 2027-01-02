# Does the model still pick the right tool?

Run these 20 requests in the assistant chat before T1 and after every tool
phase. Write down the tool it picked and how full the context was (shown under
the message box). If it starts picking wrong tools, or the tool list takes over
a quarter of the context, send only the tool groups that fit the request.

Not run yet: it needs the real model on the desktop.

| # | Request | Expected first tool | Picked | Context |
| --- | --- | --- | --- | --- |
| 1 | What needs my attention? | list_attention | | |
| 2 | How does my week look? | get_week | | |
| 3 | Remind me to call Rafi at 5pm | set_reminder | | |
| 4 | Which reminders do I have? | list_reminders | | |
| 5 | I marked the bill reminder done by mistake | list_reminders, then reopen_reminder | | |
| 6 | Any unanswered mail? | list_unanswered_mail | | |
| 7 | Find the mail about the invoice | search_mail | | |
| 8 | What did the team say in chat today? | list_chats | | |
| 9 | Which merge requests wait for my review? | list_merge_requests | | |
| 10 | What is assigned to me? | find_tasks | | |
| 11 | Move my report task to Monday | find_tasks, then reschedule_task | | |
| 12 | Add a task to write the release notes | create_task | | |
| 13 | Comment on that Jira ticket that it is fixed | add_jira_comment | | |
| 14 | Put a meeting with Sadia on Tuesday at 11 | list_calendars, then create_calendar_event | | |
| 15 | What is in the news? | list_news | | |
| 16 | What did we decide about the API last month? | search_chats or search_knowledge | | |
| 17 | Where is the deployment guide? | search_knowledge | | |
| 18 | Start Claude Code on the website project to fix the footer | list_projects, then start_coding_session | | |
| 19 | Open a pull request for my branch | open_pull_request | | |
| 20 | Remember that I prefer short answers | propose_memory | | |
