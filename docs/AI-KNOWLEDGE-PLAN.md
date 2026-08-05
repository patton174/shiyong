# AI 与知识规划数据约定

## AI 配置

普通配置以 JSON 保存，API Key 不属于此对象。桌面端先使用 Windows
DPAPI 加密密钥，再把文本模型与可选 Embedding 密钥作为独立 BLOB 保存。

只配置文本模型即可完成归纳和知识规划：

```json
{
  "schema_version": 1,
  "enabled": true,
  "provider": {
    "kind": "openai_compatible",
    "base_url": "https://api.example.com/v1",
    "chat_model": "configured-chat-model"
  },
  "request": {
    "timeout_seconds": 60,
    "temperature": 0.2
  },
  "retrieval": {
    "max_fragments": 8,
    "max_cosine_distance": 0.35
  }
}
```

需要向量召回时，再增加独立的 `embedding` 块；它可以与文本模型使用
不同地址、模型、维度和凭据：

```json
{
  "embedding": {
    "kind": "openai_compatible",
    "base_url": "http://127.0.0.1:11434/v1",
    "model": "bge-m3",
    "dimensions": 1024
  }
}
```

远程地址必须使用 HTTPS。HTTP 只允许 `localhost`、`127.0.0.0/8` 或
IPv6 loopback；URL 不允许携带用户名、密码、查询参数或片段。

## 递归知识规划

规划树是普通 SQLite 表中的版本化 JSON。`children` 可递归嵌套；一个
节点的 `record_ids` 可包含多条资料。

```json
{
  "schema_version": 1,
  "roots": [
    {
      "id": "3dcf25f0-10db-47c9-b76c-59ced380d7d8",
      "title": "经营分析",
      "description": "经营指标、月报与收入分析",
      "record_ids": [],
      "children": [
        {
          "id": "5279b0a2-4526-4360-a2f1-a972eb03eb04",
          "title": "月报处理",
          "description": "月报公式、口径与步骤",
          "record_ids": [
            "95c324f6-b3d7-49f6-b7e7-ef7cf4f1dc63",
            "c530237e-c132-48c8-9911-c8ae1e7fc2ce"
          ],
          "children": []
        }
      ]
    }
  ]
}
```

每条已归位资料同时保存一份轻量 placement：

```json
{
  "path": [
    "3dcf25f0-10db-47c9-b76c-59ced380d7d8",
    "5279b0a2-4526-4360-a2f1-a972eb03eb04"
  ],
  "node_id": "5279b0a2-4526-4360-a2f1-a972eb03eb04",
  "reason": "与现有月报处理资料语义相同"
}
```

Rust 会校验最大深度、节点 ID、同级标题、重复资料引用以及 placement
路径。AI 不能直接写 SQL，也不能直接提交整棵树；它只能选择本次上下文
中公开的节点，或提出一条新路径，随后由 Rust 确定性地修改和校验规划树。

## 保存与召回顺序

1. 原文与用途先提交到本地 SQLite。
2. AI 已启用时，记录进入 `queued`；若已配置 Embedding，则异步生成向量。
3. FTS5 始终召回精确文本；有向量时再由 sqlite-vec 计算余弦距离并使用 RRF 合并排名。
4. 只把有界的相关片段和规划轮廓发送给配置的模型服务。
5. AI 返回摘要、标签和受限归位决策。
6. Rust 校验结果，并在同一 SQLite 事务中更新资料与规划树。

没有 Embedding 时，文本模型仍会根据 FTS5 结果和既有标题树完成归纳与
规划，不会把资料标为失败。Embedding 是可重建索引，不是资料真相来源。
修改原文会清除旧向量和旧 placement；网络或 AI 失败只会把状态标记为
`failed`，不会删除原始资料。
