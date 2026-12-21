# Security

## Supported versions

Security fixes go into the latest release. Please check that you are on it before you report a problem.

## Report a vulnerability

Please don't open a public issue for a security problem. Use **Report a vulnerability** on this repository's **Security** tab instead, so the report stays private until a fix ships.

Include the Flumen version (Windows lists it under **Settings → Apps → Installed apps**), your Windows version, the steps that show the problem, and what an attacker could do with it.

Flumen is made by one person, so a reply can take a few days. You will hear back before a fix is released, and you can be credited in the release notes if you like.

## What matters most

- Another Windows user or an unexpected process reaching Flumen's local named pipe, which the `flumen` command and the MCP bridge use.
- The files Flumen writes into other apps' folders when you choose **Connect** in **Settings → AI apps**.
- Google sign-in, the stored sign-in token and calendar sync.
- Opening files: PDFs, Markdown, images, `.canvas` files, backups and calendar feeds.
- The installer and what it changes on your PC.
