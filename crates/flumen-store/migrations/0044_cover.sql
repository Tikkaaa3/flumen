-- A note page's cover image: the stored image's hash, and where its
-- vertical focal point sits, 0 (top) to 1000 (bottom). NULL has no cover.
ALTER TABLE space ADD COLUMN cover TEXT CHECK(cover IS NULL OR (length(cover) = 64 AND cover NOT GLOB '*[^0-9a-f]*'));
ALTER TABLE space ADD COLUMN cover_y INTEGER CHECK(cover_y IS NULL OR cover_y BETWEEN 0 AND 1000);
