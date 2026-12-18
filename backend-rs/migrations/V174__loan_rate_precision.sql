-- A nominal annual rate of 3.125% is stored as 0.03125. Keep up to four
-- decimal places in the percentage, including for previously entered loans.
ALTER TABLE debt ALTER COLUMN interest_rate TYPE NUMERIC(7, 6);
