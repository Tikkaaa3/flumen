-- The hardest grade a card got on the day it was last studied, 1 (Again) to
-- 4 (Easy). NULL for a card last studied before Flumen kept grades.
ALTER TABLE card_cloze_schedule ADD COLUMN last_grade INTEGER CHECK (last_grade BETWEEN 1 AND 4);
