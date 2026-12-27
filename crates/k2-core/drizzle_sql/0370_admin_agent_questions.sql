-- 0370: the Admin Agent's second switch, "Answer other agents' questions
-- for me". Two columns on the first switch's row, so it goes with it:
-- `answers_questions` 0 (the default, and every admin agent from before)
-- tells the agent nothing and lets it answer nothing.
-- `answers_server_at` is the server switch's `set_at` when the second
-- switch went on: it counts only while that is still the server switch's
-- `set_at`. A build from before 0370 that turns the server switch off and
-- on again writes a new `set_at` and never knows this column, so a right
-- the Owner withdrew there doesn't stand again after an update.
-- Written by the Owner's checked step, `POST /cli/admin-agent/questions`,
-- and by the server switch's own writer only.
ALTER TABLE admin_agents ADD COLUMN answers_questions INTEGER NOT NULL DEFAULT 0;
--> statement-breakpoint
ALTER TABLE admin_agents ADD COLUMN answers_server_at INTEGER;
