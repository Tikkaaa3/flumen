-- Focus 2.0, M18: calendars. M19 folds this into its one 1.0-to-2.0 migration.

-- A calendar Focus reads: an `.ics` link, or a calendar in the signed-in Google account.
-- `token` is Google's sync token or the link's ETag. `tasks` marks Focus's own calendar in
-- Google, where tasks go.
CREATE TABLE calendar (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    kind       TEXT    NOT NULL CHECK (kind IN ('ics', 'google')),
    source     TEXT    NOT NULL CHECK (length(source) > 0),
    name       TEXT    NOT NULL,
    shown      INTEGER NOT NULL CHECK (shown IN (0, 1)),
    tasks      INTEGER NOT NULL CHECK (tasks IN (0, 1)),
    token      TEXT,
    read_at    INTEGER,
    created_at INTEGER NOT NULL
) STRICT;

-- What a calendar sent, as text: an `.ics` link's whole feed under the key '', or one Google
-- event's JSON under its id.
CREATE TABLE calendar_entry (
    calendar BLOB NOT NULL REFERENCES calendar (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    key      TEXT NOT NULL,
    body     TEXT NOT NULL,
    PRIMARY KEY (calendar, key)
) STRICT;

-- A task's event in Focus's Google calendar, and what the two last agreed on. `due` is days
-- since 1970-01-01, and `remote_at` Google's update time of the event at that sync.
CREATE TABLE task_event (
    task       BLOB    PRIMARY KEY REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    event      TEXT    NOT NULL CHECK (length(event) > 0),
    state      TEXT    NOT NULL CHECK (state IN ('synced', 'gone', 'removed')),
    title      TEXT    NOT NULL,
    due        INTEGER NOT NULL,
    done       INTEGER NOT NULL CHECK (done IN (0, 1)),
    rule       TEXT,
    remote_at  INTEGER NOT NULL
) STRICT;

-- The signed-in Google account, at most one. The sign-in itself is in Windows Credential
-- Manager, never here.
CREATE TABLE google_account (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    email TEXT    NOT NULL
) STRICT;
