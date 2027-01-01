# Astryn privacy policy

Last updated: 1 January 2027

Astryn is an open-source desktop app that you run on your own computer. The developer runs no Astryn server, and the app has no analytics, ads or tracking. The developer never receives your data.

## Google data Astryn uses

Astryn asks only for the permissions of the Google features you turn on:

| Feature | What Astryn can do |
| --- | --- |
| Sign-in | See your account's email address, to show which account is connected |
| Gmail | Read mail. Astryn keeps a text copy of recent inbox and sent mail (the last 30 days) and doesn't download attachments. It can't send, change or delete mail. |
| Google Calendar | Read calendars and events. If you allow it, create events, and the assistant does so only after you approve each one. |
| Google Tasks | Read and change your tasks |
| Google Drive | Read files, to show the documents in the folders you pick |
| Google Chat | Read spaces, members, messages and read status. It can't send messages. |
| Google Classroom | Read your classes, your own work and grades, announcements and materials. It can't change anything. Read when the assistant needs it, not kept in the local database. |

This data is used only to show your work in Astryn, search it, notify you, and let the assistant answer, summarise and suggest actions.

## Where data is stored

- The local copy is in a database on your computer. Astryn doesn't encrypt this database, so protect your computer account and consider disk encryption.
- Sign-in tokens are kept in your operating system's keychain, not in the database.
- If you choose a knowledge folder for the assistant, Astryn also saves pages you approve and up to seven daily copies of the database there.

## Who data is shared with

Your data is never sold, used for advertising, or used by the developer to train AI models. It leaves your computer only in these cases:

- **Services you connect**, such as Google, Jira or GitHub: Astryn talks to them directly to read data and make the changes you ask for.
- **Coding sessions:** if you approve one, the task text you approved and the project files it works with go to the coding tool you chose (Claude Code or Antigravity), which has its own privacy terms.
- **Your phone or other computers:** if you turn on phone access, they reach Astryn over your own private Tailscale network. Push notifications go through your browser's push service and carry no message content.
- **Link previews:** if turned on, Astryn contacts the linked website to fetch its preview.
- **News:** with News on, Astryn downloads the public feeds of the listed news sites and Google News every 30 minutes, and pictures of the stories shown. Those sites see this computer's IP address. Stories are deleted after 7 days unless saved, and summaries are written by the local model on your computer.
- **Langfuse tracing:** off unless you turn it on and add your own keys. It then sends the assistant's prompts, thinking, answers and tool results, which can include mail, messages, calendar and work data, to the Langfuse server you entered, under that service's terms. Passwords and access tokens are blanked where Astryn recognises them.

The assistant and reports use an AI model server running on your own computer. Astryn refuses model server addresses on other computers.

## Limited use of Google data

Astryn's use and transfer of information received from Google APIs adheres to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

## Deleting your data

- **Sign out** of a Google account in Astryn's settings. Astryn asks Google to cancel its access, then deletes that account's token and its cached mail, calendar, Drive, Chat and Tasks data.
- You can also remove access at any time in your [Google Account connections](https://myaccount.google.com/connections).
- Signing out doesn't change assistant chats, saved pages, reports or daily database copies, which may contain text from your accounts. Delete those yourself. To remove everything, delete Astryn's data folder and your knowledge folder.

## Changes and contact

Changes to this policy are published in this file, and its history is public. For questions, [open an issue](https://github.com/Abrar118/astryn/issues). Issues are public, so don't include personal information.
