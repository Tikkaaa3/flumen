-- Where a line bends through, in page units from the middle of its two ends,
-- so the bend follows when the ends move. Both are NULL for a line that runs
-- as its style does, and they are set together.
ALTER TABLE connection ADD COLUMN bend_x REAL;
ALTER TABLE connection ADD COLUMN bend_y REAL
    CHECK ((bend_x IS NULL) = (bend_y IS NULL));
