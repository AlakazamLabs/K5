-- 0363: "Desktop mode" (0.47.7, experimental). Two parts, one migration.
--
-- `projects.desktop_mode`: per workspace, for every client of the room. 1
-- shows the workspace's tabs and drawers as windows on a desktop, with one
-- bottom bar in place of the top bar; 0 (the default) keeps today's tabs.
-- Written via `/cli/workspace/set {desktop_mode}` ('0' | '1') by the owner
-- or an Admin only (it remounts everyone's terminals and pages); agents
-- can't set it. Additive only: no existing row changes.
--
-- `workspace_desktops`: the desktop's shared layout, one row per
-- (project, workspace), the same key as `workspace_layouts`. `state_json`
-- holds the structure only (each window's place and size as fractions of
-- the work area, its snap, whether it is minimised, and the dock pin).
-- Which window is on top and which has focus is each client's own and is
-- never stored here. `revision` goes up by one on every write. The daemon
-- owns it; the renderer only draws it.
--
-- Safe to run again (the column re-add is skipped as a duplicate; IF NOT
-- EXISTS for the table).
ALTER TABLE projects ADD COLUMN desktop_mode INTEGER NOT NULL DEFAULT 0;
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS `workspace_desktops` (
	`project_id` text NOT NULL,
	`workspace_id` text NOT NULL,
	`state_json` text NOT NULL,
	`revision` integer DEFAULT 0 NOT NULL,
	`updated_at` integer DEFAULT (unixepoch()) NOT NULL,
	PRIMARY KEY (`project_id`, `workspace_id`),
	FOREIGN KEY (`project_id`) REFERENCES `projects`(`id`) ON UPDATE no action ON DELETE cascade
);
