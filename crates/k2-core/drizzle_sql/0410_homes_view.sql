-- 0410: how a person looks at their agents, on all their computers
-- (homes-view-v1): 'tiles' or 'list' in Home and in Server view, NULL = never
-- chosen (each app shows its own default). It moves with the person's cursor
-- (`seq`), so it lives in the same row. Two nullable columns: an older server
-- names its columns in every read and write of this table and keeps these as
-- they are. Store: `crate::homes_sync`.
ALTER TABLE homes_people ADD COLUMN view_home TEXT;
--> statement-breakpoint
ALTER TABLE homes_people ADD COLUMN view_server TEXT;
