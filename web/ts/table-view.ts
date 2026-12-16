// 全局表格视图：项目下所有单子的状态表格 + 分类（分组）与筛选
// 页面：/p/{key}/table（仅所有者 / 管理员可见，后端接口同样校验）

import { api, errMsg } from './api';
import {
  el,
  qs,
  esc,
  avatar,
  fmtDate,
  fmtDateTime,
  priorityText,
  debounce,
  hexToRgba,
} from './util';
import { openCardDetail, priorityBadge } from './card-modal';
import type { LabelDto, ProjectTable, TableCard, TableColumn } from './types';

type GroupBy = 'status' | 'priority' | 'assignee' | 'label' | 'board' | 'milestone' | 'version' | 'none';
type SortKey = 'no' | 'title' | 'status' | 'priority' | 'due' | 'updated';
type SortDir = 'asc' | 'desc';

interface Group {
  key: string;
  name: string;
  color: string;
  cards: TableCard[];
}

let root: HTMLElement | null = null;
let data: ProjectTable | null = null;
let projectKey = '';
let groupBy: GroupBy = 'status';
let fBoard = '';
let fStatus = '';
let fPriority = '';
let fAssignee = '';
let fLabel = '';
let fQ = '';
let sortKey: SortKey = 'no';
let sortDir: SortDir = 'asc';
let refreshTimer: number | undefined;
const collapsed = new Set<string>();

/* ---------- 列宽（拖动表头边界调整，存 localStorage） ---------- */
const COL_WIDTH_KEY = 'dodogo.table.colWidths';
const MIN_COL_WIDTH = 60;
const DEFAULT_COL_WIDTH: Record<string, number> = {
  'tv-col-no': 84,
  'tv-col-title': 340,
  'tv-col-board': 110,
  'tv-col-status': 120,
  'tv-col-priority': 88,
  'tv-col-assignee': 130,
  'tv-col-labels': 150,
  'tv-col-due': 120,
  'tv-col-updated': 150,
};

function loadColWidths(): Record<string, number> {
  try {
    const raw = localStorage.getItem(COL_WIDTH_KEY);
    if (!raw) return {};
    const obj = JSON.parse(raw) as unknown;
    if (!obj || typeof obj !== 'object') return {};
    const out: Record<string, number> = {};
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      if (typeof v === 'number' && v >= MIN_COL_WIDTH && v <= 1600) out[k] = Math.round(v);
    }
    return out;
  } catch {
    return {};
  }
}

function saveColWidths(): void {
  try {
    if (Object.keys(customWidths).length) localStorage.setItem(COL_WIDTH_KEY, JSON.stringify(customWidths));
    else localStorage.removeItem(COL_WIDTH_KEY);
  } catch {
    /* ignore */
  }
}

let customWidths: Record<string, number> = loadColWidths();

export function initTableView(): void {
  root = qs<HTMLElement>('#table-view');
  if (!root) return;
  projectKey = root.dataset.projectKey || '';

  qs<HTMLSelectElement>('#tv-group')?.addEventListener('change', (e) => {
    groupBy = (e.target as HTMLSelectElement).value as GroupBy;
    collapsed.clear();
    render();
  });
  qs<HTMLSelectElement>('#tv-board')?.addEventListener('change', (e) => {
    fBoard = (e.target as HTMLSelectElement).value;
    render();
  });
  qs<HTMLSelectElement>('#tv-status')?.addEventListener('change', (e) => {
    fStatus = (e.target as HTMLSelectElement).value;
    render();
  });
  qs<HTMLSelectElement>('#tv-priority')?.addEventListener('change', (e) => {
    fPriority = (e.target as HTMLSelectElement).value;
    render();
  });
  qs<HTMLSelectElement>('#tv-assignee')?.addEventListener('change', (e) => {
    fAssignee = (e.target as HTMLSelectElement).value;
    render();
  });
  qs<HTMLSelectElement>('#tv-label')?.addEventListener('change', (e) => {
    fLabel = (e.target as HTMLSelectElement).value;
    render();
  });
  const qInput = qs<HTMLInputElement>('#tv-q');
  qInput?.addEventListener(
    'input',
    debounce(() => {
      fQ = qInput.value.trim();
      render();
    }, 150),
  );
  qs('#tv-reset')?.addEventListener('click', () => {
    fBoard = '';
    fStatus = '';
    fPriority = '';
    fAssignee = '';
    fLabel = '';
    fQ = '';
    groupBy = 'status';
    sortKey = 'no';
    sortDir = 'asc';
    collapsed.clear();
    if (qInput) qInput.value = '';
    const g = qs<HTMLSelectElement>('#tv-group');
    if (g) g.value = 'status';
    for (const id of ['#tv-board', '#tv-status', '#tv-priority', '#tv-assignee', '#tv-label']) {
      const s = qs<HTMLSelectElement>(id);
      if (s) s.value = '';
    }
    render();
  });

  window.addEventListener('dodogo:card-changed', () => {
    if (refreshTimer) clearTimeout(refreshTimer);
    refreshTimer = window.setTimeout(() => void load(), 250);
  });

  void load();
}

async function load(): Promise<void> {
  if (!root) return;
  root.innerHTML = '<div class="loading">加载中…</div>';
  try {
    data = await api<ProjectTable>(`/projects/${encodeURIComponent(projectKey)}/table`);
    fillFacets();
    render();
  } catch (e) {
    root.innerHTML = `<div class="empty">${esc(errMsg(e))}</div>`;
  }
}

// ============ 工具栏选项 ============

function fillSelect(sel: HTMLSelectElement | null, placeholder: string, options: { value: string; text: string }[], keep: string): void {
  if (!sel) return;
  sel.innerHTML = '';
  sel.append(el('option', { value: '', text: placeholder }));
  for (const o of options) {
    const opt = el('option', { value: o.value, text: o.text });
    if (o.value === keep) opt.selected = true;
    sel.append(opt);
  }
}

function fillFacets(): void {
  if (!data) return;
  fillSelect(
    qs<HTMLSelectElement>('#tv-board'),
    '全部看板',
    data.boards.map((b) => ({ value: String(b.id), text: b.name })),
    fBoard,
  );
  fillSelect(
    qs<HTMLSelectElement>('#tv-status'),
    '全部状态',
    data.columns.map((c) => ({
      value: String(c.id),
      text: data!.boards.length > 1 ? `${c.name}（${c.boardName}）` : c.name,
    })),
    fStatus,
  );
  fillSelect(
    qs<HTMLSelectElement>('#tv-assignee'),
    '全部成员',
    data.members.map((m) => ({ value: String(m.id), text: m.displayName || m.username })),
    fAssignee,
  );
  fillSelect(
    qs<HTMLSelectElement>('#tv-label'),
    '全部标签',
    data.labels.map((l) => ({ value: String(l.id), text: l.name })),
    fLabel,
  );
}

// ============ 筛选与排序 ============

function filtered(): TableCard[] {
  if (!data) return [];
  const q = fQ.toLowerCase();
  const out = data.cards.filter((c) => {
    if (fBoard && String(c.boardId) !== fBoard) return false;
    if (fStatus && String(c.columnId) !== fStatus) return false;
    if (fPriority && c.priority !== fPriority) return false;
    if (fAssignee && String(c.assignee?.id ?? '') !== fAssignee) return false;
    if (fLabel && !c.labelIds.includes(Number(fLabel))) return false;
    if (q && !c.title.toLowerCase().includes(q) && !c.number.toLowerCase().includes(q)) return false;
    return true;
  });
  return out.sort(compareCards);
}

function priorityRank(p: string): number {
  const i = ['p0', 'p1', 'p2', 'p3'].indexOf(p);
  return i < 0 ? 9 : i;
}

function columnPosition(c: TableCard): number {
  const idx = data?.columns.findIndex((x) => x.id === c.columnId) ?? -1;
  return idx < 0 ? 9999 : idx;
}

function compareCards(a: TableCard, b: TableCard): number {
  let n = 0;
  switch (sortKey) {
    case 'no':
      n = a.no - b.no;
      break;
    case 'title':
      n = a.title.localeCompare(b.title, 'zh');
      break;
    case 'status':
      n = columnPosition(a) - columnPosition(b);
      break;
    case 'priority':
      n = priorityRank(a.priority) - priorityRank(b.priority);
      break;
    case 'due': {
      if (a.dueDate === b.dueDate) n = 0;
      else if (!a.dueDate) n = 1;
      else if (!b.dueDate) n = -1;
      else n = a.dueDate < b.dueDate ? -1 : 1;
      break;
    }
    case 'updated':
      n = a.updatedAt < b.updatedAt ? -1 : a.updatedAt > b.updatedAt ? 1 : 0;
      break;
  }
  if (n === 0) n = a.no - b.no;
  return sortDir === 'asc' ? n : -n;
}

// ============ 分组（分类查看） ============

function buildGroups(cards: TableCard[]): Group[] {
  if (!data) return [];
  if (groupBy === 'none') {
    return [{ key: 'all', name: '', color: '', cards }];
  }

  const groups: Group[] = [];
  const index = new Map<string, Group>();
  const push = (key: string, name: string, color: string, card: TableCard) => {
    let g = index.get(key);
    if (!g) {
      g = { key, name, color, cards: [] };
      index.set(key, g);
      groups.push(g);
    }
    g.cards.push(card);
  };

  const findCol = (id: number): TableColumn | undefined => data!.columns.find((x) => x.id === id);
  const findLabel = (id: number): LabelDto | undefined => data!.labels.find((x) => x.id === id);

  for (const card of cards) {
    switch (groupBy) {
      case 'status': {
        const col = findCol(card.columnId);
        push(`status:${card.columnId}`, card.columnName || '未知状态', card.columnColor || (col?.color ?? ''), card);
        break;
      }
      case 'priority':
        push(`priority:${card.priority}`, `${priorityText(card.priority)}（${card.priority.toUpperCase()}）`, '', card);
        break;
      case 'assignee': {
        if (card.assignee) {
          push(`assignee:${card.assignee.id}`, card.assignee.displayName || card.assignee.username, '', card);
        } else {
          push('assignee:none', '未指派', '', card);
        }
        break;
      }
      case 'label': {
        const ids = card.labelIds;
        if (!ids.length) {
          push('label:none', '无标签', '', card);
          break;
        }
        for (const lid of ids) {
          const l = findLabel(lid);
          push(`label:${lid}`, l?.name ?? `标签 ${lid}`, l?.color ?? '', card);
        }
        break;
      }
      case 'board':
        push(`board:${card.boardId}`, card.boardName || '未知看板', '', card);
        break;
      case 'milestone':
        push(
          card.milestoneId != null ? `milestone:${card.milestoneId}` : 'milestone:none',
          card.milestoneName || '无里程碑',
          '',
          card,
        );
        break;
      case 'version':
        push(
          card.versionId != null ? `version:${card.versionId}` : 'version:none',
          card.versionName || '无版本',
          '',
          card,
        );
        break;
      default:
        break;
    }
  }

  // 按维度自然顺序排序：已知实体（列 / 成员 / 标签 / 看板 / 里程碑 / 版本）在前，「无值」组在最后
  const naturalOrder = (g: Group): number => {
    const [dim, id] = g.key.split(':');
    if (id === 'none') return 100000;
    switch (dim) {
      case 'status':
        return data!.columns.findIndex((c) => String(c.id) === id);
      case 'priority':
        return priorityRank(id);
      case 'assignee':
        return data!.members.findIndex((m) => String(m.id) === id);
      case 'label':
        return data!.labels.findIndex((l) => String(l.id) === id);
      case 'board':
        return data!.boards.findIndex((b) => String(b.id) === id);
      case 'milestone':
        return data!.milestones.findIndex((m) => String(m.id) === id);
      case 'version':
        return data!.versions.findIndex((v) => String(v.id) === id);
      default:
        return 9999;
    }
  };
  groups.sort((a, b) => naturalOrder(a) - naturalOrder(b));
  return groups;
}

// ============ 渲染 ============

interface ColDef {
  key: SortKey | '';
  label: string;
  cls: string;
  /** 该列对应的分类维度（分组时隐藏） */
  dim?: GroupBy;
}

const COLS: ColDef[] = [
  { key: 'no', label: '单号', cls: 'tv-col-no' },
  { key: 'title', label: '标题', cls: 'tv-col-title' },
  { key: '', label: '看板', cls: 'tv-col-board', dim: 'board' },
  { key: 'status', label: '状态', cls: 'tv-col-status', dim: 'status' },
  { key: 'priority', label: '优先级', cls: 'tv-col-priority', dim: 'priority' },
  { key: '', label: '指派人', cls: 'tv-col-assignee', dim: 'assignee' },
  { key: '', label: '标签', cls: 'tv-col-labels', dim: 'label' },
  { key: 'due', label: '截止日期', cls: 'tv-col-due' },
  { key: 'updated', label: '更新时间', cls: 'tv-col-updated' },
];

function visibleCols(): ColDef[] {
  return COLS.filter((c) => !(c.dim && c.dim === groupBy));
}

function render(): void {
  if (!root || !data) return;
  const cards = filtered();
  const cols = visibleCols();
  root.innerHTML = '';

  const summary = qs<HTMLElement>('#table-summary');
  if (summary) {
    const groups = buildGroups(cards).length;
    const parts = [`共 ${data.cards.length} 张`, `当前显示 ${cards.length} 张`];
    if (groupBy !== 'none') parts.push(`分为 ${groups} 组`);
    summary.textContent = parts.join(' · ');
    summary.classList.toggle('muted', false);
  }

  if (!cards.length) {
    root.append(el('div', { class: 'empty', text: '没有符合条件的卡片' }));
    return;
  }

  const table = el('table', { class: 'tv-table' });
  // 列宽：自定义列宽存在时按像素固定表格总宽；否则保持 100% 铺满（浏览器按列比例伸缩）
  const colgroup = el('colgroup');
  const colEls: HTMLElement[] = [];
  const hasCustom = cols.some((c) => customWidths[c.cls] != null);
  for (const c of cols) {
    const col = el('col');
    const w = customWidths[c.cls] ?? DEFAULT_COL_WIDTH[c.cls] ?? 120;
    col.style.width = `${w}px`;
    colgroup.append(col);
    colEls.push(col);
  }
  if (hasCustom) {
    const total = cols.reduce((s, c) => s + (customWidths[c.cls] ?? DEFAULT_COL_WIDTH[c.cls] ?? 120), 0);
    table.style.width = `${total}px`;
  }
  table.append(colgroup);

  const thead = el('thead');
  const headRow = el('tr');
  cols.forEach((c, i) => {
    const th = el('th', { class: `${c.cls}${c.key ? ' sortable' : ''}` });
    th.innerHTML = esc(c.label) + (c.key && sortKey === c.key ? ` <span class="tv-sort">${sortDir === 'asc' ? '↑' : '↓'}</span>` : '');
    if (c.key) {
      th.addEventListener('click', () => {
        if (sortKey === c.key) sortDir = sortDir === 'asc' ? 'desc' : 'asc';
        else {
          sortKey = c.key as SortKey;
          sortDir = 'asc';
        }
        render();
      });
    }
    const rz = el('span', { class: 'tv-resizer', title: '拖动调整列宽，双击恢复默认' });
    rz.addEventListener('click', (e) => e.stopPropagation());
    rz.addEventListener('dblclick', (e) => {
      e.preventDefault();
      e.stopPropagation();
      customWidths = {};
      saveColWidths();
      render();
    });
    rz.addEventListener('pointerdown', (e) => {
      startResize(e as PointerEvent, i, cols, colEls, table);
    });
    th.append(rz);
    headRow.append(th);
  });
  thead.append(headRow);
  table.append(thead);

  const groups = buildGroups(cards);
  for (const g of groups) {
    const tbody = el('tbody', { class: 'tv-group' });
    if (groupBy !== 'none') {
      const isCollapsed = collapsed.has(g.key);
      const head = el('tr', { class: 'tv-group-row' });
      const td = el('td', { colspan: String(cols.length) });
      const btn = el('button', { class: 'tv-group-toggle', type: 'button' });
      btn.innerHTML =
        `<span class="tv-caret">${isCollapsed ? '▸' : '▾'}</span>` +
        (g.color ? `<i class="tv-dot" style="background:${esc(g.color)}"></i>` : '') +
        `<span class="tv-group-name">${esc(g.name)}</span>` +
        `<span class="tv-group-count">${g.cards.length}</span>`;
      btn.addEventListener('click', () => {
        if (collapsed.has(g.key)) collapsed.delete(g.key);
        else collapsed.add(g.key);
        render();
      });
      td.append(btn);
      head.append(td);
      tbody.append(head);
    }
    if (collapsed.has(g.key) && groupBy !== 'none') {
      table.append(tbody);
      continue;
    }
    for (const card of g.cards) {
      tbody.append(buildRow(card, cols));
    }
    table.append(tbody);
  }

  const wrap = el('div', { class: 'tv-scroll' });
  wrap.append(table);
  root.append(wrap);
}

/** 拖动表头右边界调整列宽（双击手柄恢复默认） */
function startResize(
  ev: PointerEvent,
  index: number,
  cols: ColDef[],
  colEls: HTMLElement[],
  table: HTMLElement,
): void {
  if (ev.button !== 0) return;
  ev.preventDefault();
  ev.stopPropagation();

  // 以当前实际渲染宽度为基准，把所有可见列锁定为像素宽度
  const ths = Array.from(table.querySelectorAll('thead th')) as HTMLElement[];
  const widths = cols.map((c, i) => {
    const rendered = ths[i]?.getBoundingClientRect().width ?? 0;
    const fallback = parseInt(colEls[i]?.style.width || '', 10) || DEFAULT_COL_WIDTH[c.cls] || 120;
    return Math.max(MIN_COL_WIDTH, Math.round(rendered || fallback));
  });
  const apply = (): void => {
    cols.forEach((c, i) => {
      colEls[i].style.width = `${widths[i]}px`;
      customWidths[c.cls] = widths[i];
    });
    table.style.width = `${widths.reduce((a, b) => a + b, 0)}px`;
  };
  apply();

  const startX = ev.clientX;
  const startW = widths[index];
  document.body.classList.add('tv-resizing');

  const onMove = (e: PointerEvent): void => {
    widths[index] = Math.max(MIN_COL_WIDTH, Math.round(startW + (e.clientX - startX)));
    apply();
  };
  const onUp = (): void => {
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onUp);
    document.body.classList.remove('tv-resizing');
    saveColWidths();
  };
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', onUp);
  window.addEventListener('pointercancel', onUp);
}

function buildRow(card: TableCard, cols: ColDef[]): HTMLElement {
  const tr = el('tr', { class: 'tv-row' + (card.status === 'archived' ? ' tv-archived' : ''), 'data-card': String(card.id) });

  for (const col of cols) {
    const td = el('td', { class: col.cls });
    switch (col.cls) {
      case 'tv-col-no':
        td.append(el('span', { class: 'tv-no', text: card.number }));
        break;
      case 'tv-col-title': {
        const t = el('div', { class: 'tv-title' });
        t.append(el('span', { class: 'tv-title-text', text: card.title }));
        if (card.status === 'archived') t.append(el('span', { class: 'chip chip-archived', text: '已归档' }));
        if (card.milestoneName) t.append(el('span', { class: 'chip chip-milestone', text: '◆ ' + card.milestoneName }));
        if (card.versionName) t.append(el('span', { class: 'chip chip-version', text: '🏷 ' + card.versionName }));
        td.append(t);
        break;
      }
      case 'tv-col-board':
        td.append(el('span', { class: 'muted', text: card.boardName }));
        break;
      case 'tv-col-status': {
        const s = el('span', { class: 'tv-status' + (card.columnIsDone ? ' is-done' : '') });
        if (card.columnColor) s.append(el('i', { class: 'tv-dot', style: `background:${card.columnColor}` }));
        s.append(el('span', { text: card.columnName || '—' }));
        td.append(s);
        break;
      }
      case 'tv-col-priority':
        td.append(priorityBadge(card.priority));
        break;
      case 'tv-col-assignee':
        if (card.assignee) {
          td.append(personLink(card.assignee));
        } else {
          td.append(el('span', { class: 'muted', text: '—' }));
        }
        break;
      case 'tv-col-labels': {
        const box = el('div', { class: 'tv-labels' });
        for (const lid of card.labelIds) {
          const l = data?.labels.find((x) => x.id === lid);
          if (!l) continue;
          box.append(el('span', { class: 'tag', style: `background:${hexToRgba(l.color, 0.16)};color:${l.color}`, text: l.name }));
        }
        td.append(box);
        break;
      }
      case 'tv-col-due': {
        if (card.dueDate) {
          const overdue = !card.columnIsDone && card.dueDate < new Date().toISOString().slice(0, 10);
          td.append(el('span', { class: 'tv-due' + (overdue ? ' overdue' : ''), text: fmtDate(card.dueDate) }));
        } else {
          td.append(el('span', { class: 'muted', text: '—' }));
        }
        break;
      }
      case 'tv-col-updated':
        td.append(el('span', { class: 'muted', text: fmtDateTime(card.updatedAt) }));
        break;
      default:
        break;
    }
    tr.append(td);
  }

  tr.addEventListener('click', (e) => {
    if ((e.target as HTMLElement).closest('a, button')) return;
    void openCardDetail(card.id);
  });
  return tr;
}

function personLink(u: { id: number; username: string; displayName?: string; avatarPath?: string | null }): HTMLElement {
  const a = el('a', { class: 'user-link tv-person', href: `/users/${u.id}` });
  a.append(avatar({ id: u.id, username: u.username, displayName: u.displayName ?? u.username, avatarPath: u.avatarPath ?? null }, 'xs'));
  a.append(el('span', { text: (u.displayName || u.username || '?').trim() }));
  return a;
}
