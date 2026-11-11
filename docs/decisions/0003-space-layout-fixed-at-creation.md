# 0003. A Space's layout is fixed at creation

## Status

Accepted on 2026-11-07.

## Context

A Space is either Pages, where text flows down sheets, or a Canvas, where text boxes and ink have positions. The same content has no single obvious form in the other layout. A page of flowing text has no positions to give its paragraphs, and boxes scattered over a canvas have no reading order to flow in. Ink makes it harder, because a margin stroke is measured from a sheet's edge and a canvas stroke from an absolute point.

## Decision

- A person chooses Pages or Canvas when creating a Space. The app has no way to change it later, and there is no conversion between the two.
- `Space` takes its layout as a constructor argument and has no setter.
- The database refuses a change with the trigger `space_layout_is_fixed`. Upserts name `layout` in the insert and never in the update.
- `Document` is built for one layout, and `Library::attach_document` ignores a document built for another layout than its Space's.

## Consequences

- Code can branch on the layout once and trust it for the Space's life. The editor holds its canvas state as `Some` exactly when the Space is a canvas.
- The model can reject records that belong to the other layout: a `Margin` stroke on a canvas, and a `Canvas` stroke or a boxed block on Pages.
- A person who picked the wrong layout has to copy the text into a new Space. Moving a capture out of the Inbox is the one supported crossing, onto the end of a document or into a new box.
- Reversing this means writing a conversion that rewrites every block, box, and stroke of a Space, deciding where its ink goes, and removing the trigger in a new migration.
