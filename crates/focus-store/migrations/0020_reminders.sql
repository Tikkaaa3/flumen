-- M20: optional task reminders and calm reminder preferences.

-- When a task's reminder should fire (UTC epoch ms) and when it last fired,
-- so sleep wake or restart catch-up never double-fires.
ALTER TABLE task ADD COLUMN remind_at INTEGER;
ALTER TABLE task ADD COLUMN reminded_at INTEGER;

-- How task reminders notify you (calm default: text toast only) and whether
-- reminders are held while a Focus timer interval is actively running.
ALTER TABLE prefs ADD COLUMN reminder_mode TEXT NOT NULL DEFAULT 'toast'
    CHECK (reminder_mode IN ('toast', 'chime', 'voice'));
ALTER TABLE prefs ADD COLUMN hold_reminders_in_focus INTEGER NOT NULL DEFAULT 1
    CHECK (hold_reminders_in_focus IN (0, 1));
