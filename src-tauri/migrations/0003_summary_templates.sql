INSERT INTO summary_templates (id, name, description, is_builtin, detail_level, sections_json) VALUES
('general', '一般會議', '整理會議重點與決議。', 1, 'standard', '[
  {"key":"purpose","title":"目的","instruction":"整理會議召開的原因與目的。"},
  {"key":"highlight","title":"重點","instruction":"列出最重要的資訊。"},
  {"key":"topic","title":"主要議題與說明","instruction":"整理討論過的議題與背景。"},
  {"key":"conclusion","title":"結論","instruction":"整理討論形成的共識。"},
  {"key":"decision","title":"已確認決議","instruction":"只列與會者明確同意的決議。"},
  {"key":"question","title":"未解決問題","instruction":"列出尚未確認或回答的問題。"},
  {"key":"risk","title":"風險","instruction":"列出原文提到的風險與限制。"},
  {"key":"follow_up","title":"後續討論方向","instruction":"整理仍需延伸討論的方向。"}
]'),
('project-progress', '專案進度', '追蹤里程碑、進度與阻礙。', 1, 'standard', '[
  {"key":"progress","title":"進度更新","instruction":"整理已完成的工作及目前進度。"},
  {"key":"milestone","title":"里程碑","instruction":"列出原文確認的里程碑與變更。"},
  {"key":"risk","title":"阻礙與風險","instruction":"記錄影響進度的問題或相依條件。"},
  {"key":"decision","title":"已確認決議","instruction":"只列已確認的專案決策。"}
]'),
('requirements', '需求討論', '整理使用情境、範圍與待確認事項。', 1, 'detailed', '[
  {"key":"context","title":"需求背景","instruction":"整理使用情境和提出需求的原因。"},
  {"key":"scope","title":"需求與範圍","instruction":"區分已確認的範圍與討論中的提案。"},
  {"key":"criteria","title":"驗收條件","instruction":"列出明確提到的條件與例外。"},
  {"key":"question","title":"待確認問題","instruction":"整理還沒有定案的需求。"},
  {"key":"decision","title":"已確認決議","instruction":"列出明確確認的需求決議。"}
]'),
('technical', '技術討論', '比較方案並整理技術取捨。', 1, 'detailed', '[
  {"key":"context","title":"技術背景","instruction":"整理問題背景與技術限制。"},
  {"key":"options","title":"方案與取捨","instruction":"列出討論過的方案、利弊和限制。"},
  {"key":"decision","title":"已確認決議","instruction":"只列確定採用的技術方案及原文提到的理由。"},
  {"key":"risk","title":"風險與待驗證問題","instruction":"保留具體的風險、疑問與待驗證假設。"}
]'),
('executive', '主管報告', '提供適合快速閱讀的重點與決策資訊。', 1, 'brief', '[
  {"key":"highlight","title":"重點摘要","instruction":"以簡短條列整理重要成果和變動。"},
  {"key":"risk","title":"影響與風險","instruction":"整理已提及的影響或阻礙。"},
  {"key":"decision","title":"已確認決議","instruction":"只列原文清楚確認的決策。"},
  {"key":"question","title":"待確認事項","instruction":"列出尚需決策或確認的事項。"}
]'),
('retrospective', '問題檢討', '整理問題、影響、原因與改善方向。', 1, 'standard', '[
  {"key":"incident","title":"問題與影響","instruction":"整理已知現象、影響及觀察。"},
  {"key":"cause","title":"原因分析","instruction":"區分已查明的原因和仍待驗證的假設。"},
  {"key":"improvement","title":"改善方向","instruction":"整理討論中的改善方案與限制。"},
  {"key":"decision","title":"已確認決議","instruction":"列出會議中明確確認的改善決議。"}
]');

UPDATE summary_templates SET is_default = 1
WHERE id = 'general' AND NOT EXISTS (SELECT 1 FROM summary_templates WHERE is_default = 1);
