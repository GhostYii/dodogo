-- ============ 评论回复（B 站式两层结构）============
-- parent_id 指向被回复的顶级评论；两层结构：顶级评论 + 其下的回复（回复的回复也挂到顶级评论下，
-- 通过 reply_to_user_id 记录「回复 @谁」）。
ALTER TABLE comments ADD COLUMN parent_id INTEGER REFERENCES comments(id) ON DELETE CASCADE;
ALTER TABLE comments ADD COLUMN reply_to_user_id INTEGER REFERENCES users(id);

CREATE INDEX IF NOT EXISTS idx_comments_parent ON comments(parent_id, created_at);
CREATE INDEX IF NOT EXISTS idx_comments_card_parent ON comments(card_id, parent_id, created_at);
