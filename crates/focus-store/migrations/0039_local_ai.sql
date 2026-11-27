-- M31: what AI apps may see, and who made a version. A folder shared with AI apps shares
-- the notes in it and in the folders inside it; only the Focus UI changes it. A version an
-- AI app's change kept names the app (a display name, such as "Claude Code") and the model
-- the agent said it runs, or NULL; both are NULL for your own versions. `ai_since` is when
-- the app's first change that version holds was kept: later changes by the same app and
-- model fold into it for five minutes from then, never longer. NULL for your own versions.
ALTER TABLE folder ADD COLUMN shared_with_ai INTEGER NOT NULL DEFAULT 0 CHECK (shared_with_ai IN (0, 1));
ALTER TABLE note_version ADD COLUMN ai_app TEXT CHECK (ai_app IS NULL OR length(trim(ai_app)) > 0);
ALTER TABLE note_version ADD COLUMN ai_model TEXT CHECK (ai_model IS NULL OR ai_app IS NOT NULL);
ALTER TABLE note_version ADD COLUMN ai_since INTEGER CHECK (ai_since IS NULL OR ai_app IS NOT NULL);
CREATE INDEX note_version_ai ON note_version (space) WHERE ai_app IS NOT NULL;
