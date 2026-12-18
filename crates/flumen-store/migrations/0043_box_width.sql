-- NULL keeps the sizing behavior of existing text boxes.
ALTER TABLE textbox ADD COLUMN fixed_width INTEGER CHECK(fixed_width IN (0,1));
