-- The floating companion: the always-on-top icon, the tray icon, the global
-- hotkey, and running in the tray after the main window closes. enabled turns
-- all four off together. It is on for new data and for data from before this
-- migration. icon_shown is the tray's show or hide, kept while the companion
-- is off. hotkey is the model's text for it, such as 'Ctrl+Alt+N', and only
-- the model parses it.
CREATE TABLE companion (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    icon_shown INTEGER NOT NULL CHECK (icon_shown IN (0, 1)),
    hotkey     TEXT    NOT NULL CHECK (hotkey <> '')
) STRICT;

INSERT INTO companion (id, enabled, icon_shown, hotkey)
VALUES (1, 1, 1, 'Ctrl+Alt+N');

-- Where the icon sits on each monitor it was dragged on. monitor is the text
-- the app names a monitor by. x and y are the icon's top-left corner from the
-- monitor's top-left corner, in logical pixels, 96 to the inch. Among the
-- monitors plugged in, the row with the greatest placed_at is where the icon
-- opens.
CREATE TABLE icon_place (
    monitor   TEXT    NOT NULL PRIMARY KEY CHECK (length(monitor) BETWEEN 1 AND 128),
    x         INTEGER NOT NULL CHECK (x BETWEEN 0 AND 32767),
    y         INTEGER NOT NULL CHECK (y BETWEEN 0 AND 32767),
    placed_at INTEGER NOT NULL
) STRICT;
