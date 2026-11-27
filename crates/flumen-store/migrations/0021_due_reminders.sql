-- M20: due-anchored reminders (`OnDue { offset_days, hour, minute }`) so
-- reminders automatically follow due-date edits and repeats without DST drift.
ALTER TABLE task ADD COLUMN remind_days INTEGER CHECK (remind_days IS NULL OR remind_days BETWEEN -365 AND 365);
ALTER TABLE task ADD COLUMN remind_min INTEGER CHECK (remind_min IS NULL OR remind_min BETWEEN 0 AND 1439);
