# Design a workspace

Offer these starting points in conversation. The user can describe any combination or provide a tree. Keep defaults quick. Never require JSON from the user.

- Default uses Projects, Topics, Quick notes, Archive.
- Minimal uses Work, Notes, Inbox, Archive and manual logging.
- Project-based uses Work/Projects, Knowledge, Inbox, Archive.
- Knowledge base uses Projects, Library, Inbox and shared Library/Research.
- PARA uses Projects, Areas, Resources, Archives and Inbox.
- Custom starts with defaults. Let the user rename, nest or share destinations.

Ask what goes where and how a new project should start. Offer names and title examples, writing languages, note layouts, logging, capture, archive and assistant rules as optional refinements. Let the user skip all remaining questions. Keep names exactly as chosen. Separate chat language from names and note contents. Explain any conflict and preview the revision. Keep AI, its Index, Preferences and Skills stable. Never infer permission to access private notes.

## Fields inside preview.workspace

- preset is default, minimal, project-based, knowledge-base, para or custom.
- paths maps projects, topics and quick to AI-relative folders. plans, decisions, diagrams and research are project-relative folders. log and roadmap are project-relative page paths. Start a project role with / to share it from AI. archive is a separate AI-relative folder.
- create is now or on_demand (default). folders and project_folders are lists of extra nested paths. pages and project_pages map relative page paths to starter Markdown. Explicit extras are created at setup even on demand. Existing pages are kept. Use the outer project and about for a project and its Index. Use project none to skip it. To initialize another project, repeat with the current workspace and project.
- detection is repository, manual or mapped. repositories maps exact working directories or repository names to AI-relative project paths. Mapped uses only these. Manual requires an explicit project.
- naming maps plan, research, topic, diagram, quick or page to a title pattern with {title} and optional {date}. For decision use e.g. ADR-{number:3} {title}. capitalization is preserve, sentence, upper or lower.
- languages maps kind, AI-relative folder or default to a language tag. Check context before writing. Kind wins, then nearest folder, then default, then notes_language. Write content in the selected language. Localize template headings yourself.
- templates maps kinds to Markdown with each field once in any order. Plan uses {goal} {steps} {open_questions}. Research uses {question} {findings} {sources}. Decision uses {context} {options} {decision} {consequences}. Status is automatic. Use real newlines encoded in JSON.
- logging is auto, manual (only when asked), off or central (shared log). quick_mode is individual, daily (untitled captures append by day), or scratch. An inbox is a quick folder. rules is a list of short behavior preferences. Respect permissions and user confirmation regardless of saved rules.

## Reconfigure

Read setup first. Preview a complete replacement, retaining all settings the user wants. To reset future routing use just preset default. Only workspace, project and about are accepted when reconfiguring. Never edit the generated configuration directly. Nothing moves on reset. To archive or move existing shared folders, preview a separate object such as {"reorganize":{"folders":["AI/Work/Old"],"move_to":"AI/Archive"}}. Use rename instead of move_to for a rename. Show affected paths and counts and wait for separate approval. Resend as answers with confirm only after yes. Folder changes support Undo. Never remove originals to simulate a move.
