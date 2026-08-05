import {
  Background,
  BackgroundVariant,
  Controls,
  Handle,
  MiniMap,
  Position,
  ReactFlow,
  useNodesState,
  type Edge,
  type FitView,
  type Node,
  type NodeProps,
} from "@xyflow/react";
import {
  forceCenter,
  forceCollide,
  forceLink,
  forceManyBody,
  forceRadial,
  forceSimulation,
  forceX,
  forceY,
  type SimulationLinkDatum,
  type SimulationNodeDatum,
} from "d3-force";
import {
  ArrowRight,
  Check,
  FileText,
  FolderTree,
  Network,
  Plus,
  X,
} from "lucide-react";
import {
  createContext,
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import "@xyflow/react/dist/style.css";
import type {
  KnowledgeNode,
  KnowledgePlan,
  NoteSummary,
  StructuredKnowledgeRecord,
} from "../lib/api";

type DisplayField = { label: string; value: string };
type SemanticNodeData = {
  kind: "hub" | "domain" | "category" | "record";
  label: string;
  subtitle: string;
  description?: string;
  sourceNoteId?: string;
  recordId?: string;
  selected: boolean;
};
type SemanticFlowNode = Node<SemanticNodeData, "semantic">;

interface KnowledgeGraphProps {
  plan: KnowledgePlan;
  records: StructuredKnowledgeRecord[];
  notesById: Map<string, NoteSummary>;
  selectedNoteIds: Set<string>;
  selectionDisabled: boolean;
  onToggleNote: (noteId: string) => void;
  onOpenSource: (noteId: string) => void;
}

type SemanticLayout = {
  nodes: SemanticFlowNode[];
  edges: Edge[];
  truncated: boolean;
};

const MAX_GRAPH_NODES = 240;
const GraphNodeActivationContext = createContext<(nodeId: string) => void>(() => undefined);

interface ForceNode extends SimulationNodeDatum {
  id: string;
  kind: SemanticNodeData["kind"];
}

interface ForceLink extends SimulationLinkDatum<ForceNode> {
  source: string | ForceNode;
  target: string | ForceNode;
}

function fieldLabel(value: string) {
  return value.replaceAll("_", " ").replace(/\s+/g, " ").trim();
}

function displayFields(value: unknown, prefix = "", depth = 0): DisplayField[] {
  if (!value || typeof value !== "object" || Array.isArray(value) || depth > 2) return [];
  return Object.entries(value as Record<string, unknown>).flatMap(([key, item]) => {
    const label = [prefix, fieldLabel(key)].filter(Boolean).join(" · ");
    if (item === null || item === undefined) return [{ label, value: "未填写" }];
    if (typeof item === "string") return [{ label, value: item || "未填写" }];
    if (typeof item === "number") return [{ label, value: item.toLocaleString("zh-CN") }];
    if (typeof item === "boolean") return [{ label, value: item ? "是" : "否" }];
    if (Array.isArray(item)) {
      const simple = item.filter((entry) => ["string", "number", "boolean"].includes(typeof entry));
      return [{
        label,
        value: simple.length === item.length ? simple.join("、") || "无" : `${item.length} 项`,
      }];
    }
    const nested = displayFields(item, label, depth + 1);
    return nested.length > 0 ? nested : [{ label, value: "结构化内容" }];
  });
}

function countNodeRecords(node: KnowledgeNode): number {
  return node.record_ids.length + node.children.reduce(
    (total, child) => total + countNodeRecords(child),
    0,
  );
}

function semanticLayout(
  plan: KnowledgePlan,
  recordsById: Map<string, StructuredKnowledgeRecord>,
  notesById: Map<string, NoteSummary>,
): SemanticLayout {
  const nodes: SemanticFlowNode[] = [
    {
      id: "knowledge-hub",
      type: "semantic",
      position: { x: 0, y: 0 },
      data: {
        kind: "hub",
        label: "拾用知识库",
        subtitle: `${plan.roots.length} 个知识领域`,
        description: "围绕用途形成的本地知识网络",
        selected: false,
      },
      draggable: true,
      deletable: false,
    },
  ];
  const edges: Edge[] = [];
  let truncated = false;

  function placeCategory(
    node: KnowledgeNode,
    depth: number,
    parentId: string,
  ) {
    if (nodes.length >= MAX_GRAPH_NODES) {
      truncated = true;
      return;
    }
    const kind = depth === 0 ? "domain" : "category";
    nodes.push({
      id: node.id,
      type: "semantic",
      position: { x: 0, y: 0 },
      data: {
        kind,
        label: node.title,
        subtitle: `${countNodeRecords(node)} 条记录`,
        description: node.description ?? undefined,
        selected: false,
      },
      draggable: true,
      deletable: false,
    });
    edges.push({
      id: `relation:${parentId}:${node.id}`,
      source: parentId,
      target: node.id,
      type: "straight",
      deletable: false,
      focusable: false,
      className: depth === 0 ? "semantic-edge is-domain" : "semantic-edge",
    });

    const entries = [
      ...node.children.map((child) => ({ kind: "category" as const, child })),
      ...node.record_ids.map((recordId) => ({ kind: "record" as const, recordId })),
    ];
    for (const entry of entries) {
      if (nodes.length >= MAX_GRAPH_NODES) {
        truncated = true;
        break;
      }
      if (entry.kind === "category") {
        placeCategory(entry.child, depth + 1, node.id);
        continue;
      }

      const record = recordsById.get(entry.recordId);
      const sourceNoteId = record?.source_note_id ?? entry.recordId;
      const note = notesById.get(sourceNoteId);
      const graphId = `record:${entry.recordId}`;
      nodes.push({
        id: graphId,
        type: "semantic",
        position: { x: 0, y: 0 },
        data: {
          kind: "record",
          label: record?.title ?? note?.purpose ?? "旧资料记录",
          subtitle: record?.record_type ?? note?.source_app ?? "来源资料",
          description: record?.content ?? note?.original_preview,
          sourceNoteId,
          recordId: record?.id,
          selected: false,
        },
        draggable: true,
        deletable: false,
      });
      edges.push({
        id: `relation:${node.id}:${graphId}`,
        source: node.id,
        target: graphId,
        type: "straight",
        deletable: false,
        focusable: false,
        data: { sourceNoteId },
        className: "semantic-edge is-record",
      });
    }
  }

  plan.roots.forEach((root) => placeCategory(root, 0, "knowledge-hub"));

  const forceNodes: ForceNode[] = nodes.map((node, index) => {
    const angle = index * Math.PI * (3 - Math.sqrt(5));
    const radius = index === 0 ? 0 : 58 * Math.sqrt(index);
    const isHub = node.data.kind === "hub";
    return {
      id: node.id,
      kind: node.data.kind,
      x: Math.cos(angle) * radius,
      y: Math.sin(angle) * radius,
      fx: isHub ? 0 : undefined,
      fy: isHub ? 0 : undefined,
    };
  });
  const forceLinks: ForceLink[] = edges.map((edge) => ({
    source: edge.source,
    target: edge.target,
  }));
  const simulation = forceSimulation(forceNodes)
    .force(
      "link",
      forceLink<ForceNode, ForceLink>(forceLinks)
        .id((node) => node.id)
        .distance((link) => {
          const target = typeof link.target === "string" ? null : link.target;
          return target?.kind === "record" ? 118 : 142;
        })
        .strength(0.52),
    )
    .force(
      "charge",
      forceManyBody<ForceNode>().strength((node) =>
        node.kind === "hub" ? -760 : node.kind === "domain" ? -540 : -360,
      ),
    )
    .force(
      "collision",
      forceCollide<ForceNode>()
        .radius((node) => node.kind === "hub" ? 82 : node.kind === "domain" ? 88 : 82)
        .strength(0.92)
        .iterations(3),
    )
    .force(
      "orbit",
      forceRadial<ForceNode>(
        (node) => node.kind === "hub" ? 0 : node.kind === "domain" ? 150 : node.kind === "category" ? 230 : 300,
        0,
        0,
      ).strength((node) => node.kind === "hub" ? 1 : 0.72),
    )
    .force("center", forceCenter(0, 0))
    .force("x", forceX<ForceNode>(0).strength((node) => node.kind === "hub" ? 1 : 0.02))
    .force("y", forceY<ForceNode>(0).strength((node) => node.kind === "hub" ? 1 : 0.02))
    .stop();
  simulation.tick(Math.min(180, 100 + Math.ceil(nodes.length / 2)));
  simulation.stop();

  const positions = new Map(forceNodes.map((node) => [node.id, node]));
  return {
    nodes: nodes.map((node) => {
      const position = positions.get(node.id);
      return {
        ...node,
        position: {
          x: (position?.x ?? 0) * 1.28 - (node.data.kind === "hub" ? 64 : 82),
          y: (position?.y ?? 0) * 0.72 - (node.data.kind === "hub" ? 64 : 28),
        },
      };
    }),
    edges,
    truncated,
  };
}

const SemanticNodeCard = memo(function SemanticNodeCard({ id, data, selected }: NodeProps<SemanticFlowNode>) {
  const activateNode = useContext(GraphNodeActivationContext);
  const icon = data.kind === "record"
    ? <FileText size={16} aria-hidden="true" />
    : data.kind === "hub"
      ? <Network size={18} aria-hidden="true" />
      : <FolderTree size={16} aria-hidden="true" />;
  return (
    <div
      className={`semantic-node-card is-${data.kind}${data.selected ? " is-in-scope" : ""}${selected ? " is-active" : ""}`}
      role="button"
      tabIndex={0}
      aria-label={`查看${data.label}详情`}
      onKeyDown={(event) => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        event.stopPropagation();
        activateNode(id);
      }}
    >
      <Handle type="target" position={Position.Left} isConnectable={false} />
      <span className="semantic-node-icon">{icon}</span>
      <span className="semantic-node-copy">
        <strong>{data.label}</strong>
        <small>{data.subtitle}</small>
      </span>
      {data.selected && <span className="semantic-node-check"><Check size={11} aria-hidden="true" /></span>}
      <Handle type="source" position={Position.Right} isConnectable={false} />
    </div>
  );
});

const NODE_TYPES = { semantic: SemanticNodeCard };

export function KnowledgeGraph({
  plan,
  records,
  notesById,
  selectedNoteIds,
  selectionDisabled,
  onToggleNote,
  onOpenSource,
}: KnowledgeGraphProps) {
  const recordsById = useMemo(
    () => new Map(records.map((record) => [record.id, record])),
    [records],
  );
  const layout = useMemo(
    () => semanticLayout(plan, recordsById, notesById),
    [notesById, plan, recordsById],
  );
  const displayNodes = useMemo(
    () => layout.nodes.map((node) => ({
      ...node,
      data: {
        ...node.data,
        selected: Boolean(
          node.data.sourceNoteId && selectedNoteIds.has(node.data.sourceNoteId),
        ),
      },
    })),
    [layout.nodes, selectedNoteIds],
  );
  const displayEdges = useMemo(
    () => layout.edges.map((edge) => {
      const sourceNoteId = (edge.data as { sourceNoteId?: string } | undefined)?.sourceNoteId;
      const selected = Boolean(sourceNoteId && selectedNoteIds.has(sourceNoteId));
      return {
        ...edge,
        animated: selected,
        className: `${edge.className ?? ""}${selected ? " is-selected" : ""}`.trim(),
      };
    }),
    [layout.edges, selectedNoteIds],
  );
  const [flowNodes, setFlowNodes, onNodesChange] = useNodesState(displayNodes);
  useEffect(() => {
    setFlowNodes((current) => {
      const sameGraph = current.length === displayNodes.length &&
        current.every((node) => displayNodes.some((candidate) => candidate.id === node.id));
      if (!sameGraph) return displayNodes;
      const currentById = new Map(current.map((node) => [node.id, node]));
      return displayNodes.map((node) => ({
        ...node,
        position: currentById.get(node.id)?.position ?? node.position,
      }));
    });
  }, [displayNodes, setFlowNodes]);
  const [activeNodeId, setActiveNodeId] = useState<string | null>(null);
  const fitViewRef = useRef<FitView<SemanticFlowNode> | null>(null);
  const activateNode = useCallback((nodeId: string) => setActiveNodeId(nodeId), []);
  const activeNode = flowNodes.find((node) => node.id === activeNodeId) ?? null;
  const activeRecord = activeNode?.data.recordId
    ? recordsById.get(activeNode.data.recordId) ?? null
    : null;
  const activeSourceNoteId = activeRecord?.source_note_id ?? activeNode?.data.sourceNoteId ?? null;
  const activeSource = activeSourceNoteId ? notesById.get(activeSourceNoteId) ?? null : null;
  const activeLabel = activeRecord?.title ?? activeSource?.purpose ?? activeNode?.data.label ?? "知识记录";
  const activeContent = activeRecord?.content
    ?? activeSource?.original_preview
    ?? activeNode?.data.description
    ?? "选择知识记录可查看结构字段和来源。";
  const activeSelected = Boolean(activeSourceNoteId && selectedNoteIds.has(activeSourceNoteId));
  const activeFields = useMemo(
    () => displayFields(activeRecord?.fields).slice(0, 8),
    [activeRecord?.fields],
  );

  useEffect(() => {
    let innerFrame = 0;
    const outerFrame = window.requestAnimationFrame(() => {
      innerFrame = window.requestAnimationFrame(() => {
        void fitViewRef.current?.({
          padding: activeNodeId ? 0.12 : 0.18,
          maxZoom: 1.08,
        });
      });
    });
    return () => {
      window.cancelAnimationFrame(outerFrame);
      if (innerFrame) window.cancelAnimationFrame(innerFrame);
    };
  }, [activeNodeId]);

  if (layout.nodes.length <= 1) {
    return (
      <div className="graph-empty">
        <Network size={24} aria-hidden="true" />
        <strong>还没有可绘制的关系</strong>
        <span>完成一次知识规划后，分类和结构化记录会显示在这里。</span>
      </div>
    );
  }

  return (
    <section
      className="knowledge-graph knowledge-constellation"
      aria-label="可视化知识图谱"
      onKeyDown={(event) => {
        if (event.key === "Escape" && activeNodeId) setActiveNodeId(null);
      }}
    >
      <header className="graph-toolbar">
        <div className="graph-toolbar-intro">
          <div className="graph-legend" aria-label="图谱图例">
            <span><i className="is-category" aria-hidden="true" />知识领域</span>
            <span><i className="is-record" aria-hidden="true" />知识记录</span>
            <span><i className="is-selected" aria-hidden="true" />待重新规划</span>
          </div>
          <span className="graph-overview">
            {layout.nodes.length}{layout.truncated ? "+" : ""} 个节点 · {layout.edges.length} 条关联
          </span>
        </div>
        <span className="graph-interaction-hint">拖动探索 · 滚轮缩放 · 点击查看</span>
      </header>

      <div className="graph-stage">
        <div className="graph-canvas" aria-label="语义星图画布">
          <GraphNodeActivationContext.Provider value={activateNode}>
            <ReactFlow
              nodes={flowNodes}
              edges={displayEdges}
              nodeTypes={NODE_TYPES}
              onInit={(instance) => {
                fitViewRef.current = instance.fitView;
              }}
              onNodesChange={onNodesChange}
              fitView
              fitViewOptions={{ padding: 0.18, maxZoom: 1.08 }}
              minZoom={0.35}
              maxZoom={1.7}
              nodesConnectable={false}
              nodesFocusable={false}
              edgesFocusable={false}
              edgesReconnectable={false}
              deleteKeyCode={null}
              onlyRenderVisibleElements
              elementsSelectable
              onNodeClick={(_, node) => activateNode(node.id)}
              onPaneClick={() => setActiveNodeId(null)}
              colorMode={document.documentElement.dataset.theme === "dark" ? "dark" : "light"}
              ariaLabelConfig={{
                "controls.ariaLabel": "图谱视图控制",
                "controls.zoomIn.ariaLabel": "放大图谱",
                "controls.zoomOut.ariaLabel": "缩小图谱",
                "controls.fitView.ariaLabel": "适应画布",
                "minimap.ariaLabel": "图谱缩略图",
                "node.a11yDescription.default": "按 Enter 或空格查看节点详情。",
              }}
              proOptions={{ hideAttribution: true }}
            >
              <Background variant={BackgroundVariant.Cross} gap={32} size={1.25} />
              <Controls aria-label="图谱缩放控制" showInteractive={false} position="top-right" />
            {layout.nodes.length > 24 && (
              <MiniMap
                pannable
                zoomable
                position="bottom-left"
                nodeColor={(node) => {
                  const kind = (node.data as SemanticNodeData).kind;
                if (kind === "hub") return "var(--primary)";
                if (kind === "record") return "var(--panel)";
                return "var(--primary-soft-strong)";
              }}
            />
          )}
            </ReactFlow>
          </GraphNodeActivationContext.Provider>
        </div>

        {activeNode && (
          <aside className="graph-inspector" aria-label="当前知识节点" aria-live="polite">
            <button
              type="button"
              className="graph-inspector-close"
              onClick={() => setActiveNodeId(null)}
              aria-label="关闭节点详情"
              title="关闭"
            >
              <X size={14} aria-hidden="true" />
            </button>
            <div className="graph-inspector-main">
              <span>{activeRecord?.record_type ?? activeNode.data.kind}</span>
              <strong>{activeLabel}</strong>
              <p>{activeContent}</p>
            </div>
            {activeFields.length > 0 && (
              <div className="graph-inspector-fields">
                <span>结构字段</span>
                <dl>
                  {activeFields.map((field) => (
                    <div key={`${field.label}:${field.value}`}>
                      <dt>{field.label}</dt>
                      <dd>{field.value}</dd>
                    </div>
                  ))}
                </dl>
              </div>
            )}
            {activeRecord && activeRecord.tags.length > 0 && (
              <div className="graph-inspector-tags" aria-label="记录标签">
                {activeRecord.tags.map((tag) => <span key={tag}>{tag}</span>)}
              </div>
            )}
            {activeSourceNoteId && (
              <div className="graph-inspector-actions" aria-label="来源资料操作">
                <button
                  type="button"
                  className={`graph-selection-action${activeSelected ? " is-selected" : ""}`}
                  disabled={selectionDisabled}
                  aria-pressed={activeSelected}
                  onClick={() => onToggleNote(activeSourceNoteId)}
                >
                  {activeSelected ? <Check size={14} aria-hidden="true" /> : <Plus size={14} aria-hidden="true" />}
                  {activeSelected ? "移出重新规划" : "加入重新规划"}
                </button>
                <button type="button" className="graph-source-action" onClick={() => onOpenSource(activeSourceNoteId)}>
                  查看来源
                  <ArrowRight size={14} aria-hidden="true" />
                </button>
              </div>
            )}
          </aside>
        )}
      </div>
    </section>
  );
}
