import {
  closestCenter,
  DndContext,
  type DragEndEvent,
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
} from '@dnd-kit/core';
import {
  arrayMove,
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Copy,
  Edit3,
  GripVertical,
  Plus,
  RotateCcw,
  Search,
  Trash2,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { NodeFormDrawer } from '@/components/nodes/NodeFormDrawer';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/controls';
import { Input } from '@/components/ui/input';
import { formatBytes } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useToast } from '@/providers/toast';

interface SortableNodeRowProps {
  node: Schemas['AdminServerDto'];
  selected: boolean;
  dragDisabled: boolean;
  onToggleSelect: (id: number) => void;
  onQuickUpdate: (id: number, patch: { show?: boolean; enabled?: boolean }) => void;
  onEdit: (node: Schemas['AdminServerDto']) => void;
  onCopy: (id: number) => void;
  onResetTraffic: (id: number) => void;
  onDelete: (id: number) => void;
}

function SortableNodeRow({
  node,
  selected,
  dragDisabled,
  onToggleSelect,
  onQuickUpdate,
  onEdit,
  onCopy,
  onResetTraffic,
  onDelete,
}: SortableNodeRowProps) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: node.id,
    disabled: dragDisabled,
  });

  const style = {
    transform: CSS.Transform.toString(transform),
    transition,
  };

  return (
    <tr
      ref={setNodeRef}
      style={style}
      className={cn(
        'hover:bg-subtle/35 transition-colors duration-150',
        selected && 'bg-brand-soft/45',
        isDragging && 'bg-subtle opacity-80',
      )}
    >
      <td className="px-3 py-3 w-16">
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={dragDisabled}
            className={cn(
              'text-muted hover:text-foreground cursor-grab active:cursor-grabbing',
              dragDisabled && 'opacity-30 cursor-not-allowed',
            )}
            aria-label="拖拽排序"
            {...attributes}
            {...listeners}
          >
            <GripVertical className="h-4 w-4" />
          </button>
          <input
            type="checkbox"
            checked={selected}
            onChange={() => onToggleSelect(node.id)}
            className="h-4 w-4 rounded border-border accent-brand cursor-pointer"
          />
        </div>
      </td>

      <td className="px-3 py-3 font-mono text-xs text-secondary">#{node.id}</td>

      <td className="px-3 py-3">
        <div className="flex items-center gap-2">
          <span
            className={cn(
              'h-2 w-2 rounded-full shrink-0',
              node.is_online ? 'bg-success' : 'bg-muted',
            )}
            title={node.is_online ? '节点在线' : '节点离线'}
          />
          <span className="font-medium text-foreground">{node.name}</span>
          <span className="rounded bg-brand-soft px-1.5 py-0.5 text-[11px] font-semibold text-brand">
            {node.type.toUpperCase()}
          </span>
        </div>
        {node.groups.length > 0 && (
          <div className="mt-1 flex flex-wrap gap-1">
            {node.groups.map((g) => (
              <span
                key={g.id}
                className="rounded bg-subtle px-1.5 py-0.5 text-[11px] text-secondary"
              >
                {g.name}
              </span>
            ))}
          </div>
        )}
      </td>

      <td className="px-3 py-3 font-mono text-xs text-secondary">
        {node.host}:{node.port}
      </td>

      <td className="px-3 py-3 text-xs font-medium text-foreground">{node.rate}x</td>

      <td className="px-3 py-3 text-xs text-secondary">
        {formatBytes(node.u + node.d)}
      </td>

      <td className="px-3 py-3">
        <Switch
          checked={node.show}
          onCheckedChange={(checked) => onQuickUpdate(node.id, { show: checked })}
        />
      </td>

      <td className="px-3 py-3">
        <Switch
          checked={node.enabled}
          onCheckedChange={(checked) => onQuickUpdate(node.id, { enabled: checked })}
        />
      </td>

      <td className="px-3 py-3 text-right whitespace-nowrap">
        <div className="inline-flex items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={() => onEdit(node)}
            title="编辑节点"
          >
            <Edit3 className="h-3.5 w-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={() => onCopy(node.id)}
            title="复制节点"
          >
            <Copy className="h-3.5 w-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={() => onResetTraffic(node.id)}
            title="清零节点统计流量"
          >
            <RotateCcw className="h-3.5 w-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={() => onDelete(node.id)}
            title="删除节点"
          >
            <Trash2 className="h-3.5 w-3.5 text-danger" />
          </Button>
        </div>
      </td>
    </tr>
  );
}

export function NodesPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [protocolFilter, setProtocolFilter] = useState<string>('ALL');
  const [keyword, setKeyword] = useState('');
  const [orderedNodes, setOrderedNodes] = useState<Schemas['AdminServerDto'][]>([]);
  const [selectedIds, setSelectedIds] = useState<number[]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editingNode, setEditingNode] = useState<Schemas['AdminServerDto'] | null>(null);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 5 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  const nodesQuery = useQuery({
    queryKey: ['admin', 'nodes'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/manage/getNodes', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const groupsQuery = useQuery({
    queryKey: ['admin', 'server-groups'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/group/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const routesQuery = useQuery({
    queryKey: ['admin', 'server-routes'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/route/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const machinesQuery = useQuery({
    queryKey: ['admin', 'server-machines'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/machine/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  useEffect(() => {
    if (nodesQuery.data) {
      setOrderedNodes(nodesQuery.data);
    }
  }, [nodesQuery.data]);

  const invalidateNodes = () => {
    void queryClient.invalidateQueries({ queryKey: ['admin', 'nodes'] });
  };

  const sortMutation = useMutation({
    mutationFn: async (ids: number[]) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/sort', {
          params: { path: adminPathParams() },
          body: { ids },
        }),
      ),
    onSuccess: () => {
      invalidateNodes();
      toast.success('节点排序已更新');
    },
    onError: (err) => {
      invalidateNodes();
      toast.error(err instanceof ApiRequestError ? err.message : '排序保存失败');
    },
  });

  const quickUpdateMutation = useMutation({
    mutationFn: async ({
      id,
      patch,
    }: {
      id: number;
      patch: { show?: boolean; enabled?: boolean };
    }) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/update', {
          params: { path: adminPathParams() },
          body: { id, ...patch },
        }),
      ),
    onSuccess: invalidateNodes,
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '更新状态失败');
    },
  });

  const copyMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/copy', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidateNodes();
      toast.success('节点已复制');
    },
  });

  const resetTrafficMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/resetTraffic', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidateNodes();
      toast.success('节点累计流量已清零');
    },
  });

  const deleteMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidateNodes();
      toast.success('节点已删除');
    },
  });

  const batchDeleteMutation = useMutation({
    mutationFn: async (ids: number[]) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/batchDelete', {
          params: { path: adminPathParams() },
          body: { ids },
        }),
      ),
    onSuccess: () => {
      setSelectedIds([]);
      invalidateNodes();
      toast.success('已批量删除选中节点');
    },
  });

  const batchResetMutation = useMutation({
    mutationFn: async (ids: number[]) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/batchResetTraffic', {
          params: { path: adminPathParams() },
          body: { ids },
        }),
      ),
    onSuccess: () => {
      setSelectedIds([]);
      invalidateNodes();
      toast.success('已批量清零选中节点流量');
    },
  });

  const isFiltered = protocolFilter !== 'ALL' || keyword.trim().length > 0;

  const visibleNodes = useMemo(() => {
    const kw = keyword.trim().toLowerCase();
    return orderedNodes.filter((n) => {
      if (protocolFilter !== 'ALL' && n.type !== protocolFilter) return false;
      if (!kw) return true;
      return (
        n.name.toLowerCase().includes(kw) ||
        n.host.toLowerCase().includes(kw) ||
        n.tags.some((t) => t.toLowerCase().includes(kw))
      );
    });
  }, [keyword, orderedNodes, protocolFilter]);

  const handleDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const oldIndex = orderedNodes.findIndex((item) => item.id === active.id);
    const newIndex = orderedNodes.findIndex((item) => item.id === over.id);
    if (oldIndex < 0 || newIndex < 0) return;

    const next = arrayMove(orderedNodes, oldIndex, newIndex);
    setOrderedNodes(next);
    sortMutation.mutate(next.map((item) => item.id));
  };

  const toggleSelect = (id: number) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((i) => i !== id) : [...prev, id],
    );
  };

  const protocols = useMemo(() => {
    const set = new Set<string>();
    for (const n of orderedNodes) set.add(n.type);
    return Array.from(set);
  }, [orderedNodes]);

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">代理节点管理</h1>
          <p className="text-xs text-secondary">
            支持多协议动态表单、Reality/ECH 密钥对一键生成及左侧手柄拖拽调整订阅排序。
          </p>
        </div>

        <Button
          type="button"
          onClick={() => {
            setEditingNode(null);
            setDrawerOpen(true);
          }}
        >
          <Plus className="h-4 w-4" />
          <span>新建节点</span>
        </Button>
      </div>

      {/* Filter & Batch Bar */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => setProtocolFilter('ALL')}
            className={cn(
              'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
              protocolFilter === 'ALL'
                ? 'bg-brand text-brand-fg'
                : 'border border-border bg-surface text-secondary hover:text-foreground',
            )}
          >
            全部 ({orderedNodes.length})
          </button>
          {protocols.map((proto) => (
            <button
              key={proto}
              type="button"
              onClick={() => setProtocolFilter(proto)}
              className={cn(
                'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
                protocolFilter === proto
                  ? 'bg-brand text-brand-fg'
                  : 'border border-border bg-surface text-secondary hover:text-foreground',
              )}
            >
              {proto.toUpperCase()}
            </button>
          ))}
        </div>

        <div className="flex items-center gap-2">
          {selectedIds.length > 0 && (
            <>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => batchResetMutation.mutate(selectedIds)}
              >
                批量清零流量 ({selectedIds.length})
              </Button>
              <Button
                type="button"
                variant="danger"
                size="sm"
                onClick={() => batchDeleteMutation.mutate(selectedIds)}
              >
                批量删除 ({selectedIds.length})
              </Button>
            </>
          )}
          <div className="relative w-full sm:w-60">
            <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-muted" />
            <Input
              value={keyword}
              onChange={(e) => setKeyword(e.target.value)}
              placeholder="搜索名称、域名或标签..."
              className="pl-9"
            />
          </div>
        </div>
      </div>

      {/* Drag-Sortable Nodes Table */}
      <div className="overflow-hidden rounded-xl border border-border bg-surface">
        <div className="overflow-x-auto">
          <DndContext
            sensors={sensors}
            collisionDetection={closestCenter}
            onDragEnd={handleDragEnd}
          >
            <table className="w-full text-left text-sm">
              <thead>
                <tr className="border-b border-border bg-subtle/45 text-xs font-medium text-secondary">
                  <th className="px-3 py-3 w-16">
                    <input
                      type="checkbox"
                      checked={
                        visibleNodes.length > 0 &&
                        visibleNodes.every((n) => selectedIds.includes(n.id))
                      }
                      onChange={(e) =>
                        setSelectedIds(
                          e.target.checked ? visibleNodes.map((n) => n.id) : [],
                        )
                      }
                      className="ml-6 h-4 w-4 rounded border-border accent-brand cursor-pointer"
                    />
                  </th>
                  <th className="px-3 py-3">ID</th>
                  <th className="px-3 py-3">节点名称 / 权限组</th>
                  <th className="px-3 py-3">连接地址</th>
                  <th className="px-3 py-3">倍率</th>
                  <th className="px-3 py-3">已用流量</th>
                  <th className="px-3 py-3">展示</th>
                  <th className="px-3 py-3">同步</th>
                  <th className="px-3 py-3 text-right">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {nodesQuery.isLoading ? (
                  <tr>
                    <td colSpan={9} className="px-4 py-10 text-center text-secondary">
                      正在加载节点列表...
                    </td>
                  </tr>
                ) : visibleNodes.length === 0 ? (
                  <tr>
                    <td colSpan={9} className="px-4 py-10 text-center text-secondary">
                      暂无节点记录
                    </td>
                  </tr>
                ) : (
                  <SortableContext
                    items={visibleNodes.map((n) => n.id)}
                    strategy={verticalListSortingStrategy}
                  >
                    {visibleNodes.map((node) => (
                      <SortableNodeRow
                        key={node.id}
                        node={node}
                        selected={selectedIds.includes(node.id)}
                        dragDisabled={isFiltered}
                        onToggleSelect={toggleSelect}
                        onQuickUpdate={(id, patch) =>
                          quickUpdateMutation.mutate({ id, patch })
                        }
                        onEdit={(n) => {
                          setEditingNode(n);
                          setDrawerOpen(true);
                        }}
                        onCopy={(id) => copyMutation.mutate(id)}
                        onResetTraffic={(id) => resetTrafficMutation.mutate(id)}
                        onDelete={(id) => deleteMutation.mutate(id)}
                      />
                    ))}
                  </SortableContext>
                )}
              </tbody>
            </table>
          </DndContext>
        </div>
      </div>

      <NodeFormDrawer
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
        editingNode={editingNode}
        allNodes={orderedNodes}
        groups={groupsQuery.data ?? []}
        routes={routesQuery.data ?? []}
        machines={machinesQuery.data ?? []}
      />
    </div>
  );
}
