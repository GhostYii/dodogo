// 「新建卡片」弹窗：一次性填齐标题、描述、指派人、优先级、日期、工时、标签、里程碑、版本
// 提交 POST /columns/{columnId}/cards，成功后回调 onCreated（通常是重新加载看板）

import { api, errMsg } from './api';
import { createWysiwygEditor } from './editor';
import { closeModal, openModal } from './modal';
import { toast } from './toast';
import { el, formField, priorityText, selectBox } from './util';
import type { AssigneeDto, LabelDto, MilestoneDto, VersionDto } from './types';

export interface NewCardOptions {
  /** 项目 Key，用于拉取里程碑/版本 */
  projectKey: string;
  columnId: number;
  columnName: string;
  members: AssigneeDto[];
  labels: LabelDto[];
  /** 创建成功后的回调（看板重新加载） */
  onCreated: () => void | Promise<void>;
}

const PRIORITY_ORDER = ['p1', 'p2', 'p3', 'p0'];

/** 打开「新建卡片」弹窗。 */
export function openNewCardDialog(opts: NewCardOptions): void {
  const titleInput = el('input', {
    class: 'input',
    type: 'text',
    placeholder: '卡片标题，例如：重构道具丢弃/拾取逻辑',
    maxlength: '200',
  }) as HTMLInputElement;

  const wys = createWysiwygEditor({ placeholder: '补充描述（可选），支持 Markdown；可直接粘贴图片' });
  wys.root.classList.add('new-card-desc');

  const assigneeSel = selectBox(
    [{ value: '', text: '未指派' }, ...opts.members.map((m) => ({ value: String(m.id), text: m.displayName || m.username }))],
    '',
  );

  const prioSel = selectBox(
    PRIORITY_ORDER.map((p) => ({ value: p, text: `${p.toUpperCase()} · ${priorityText(p)}` })),
    'p2',
  );

  const startInput = el('input', { class: 'input', type: 'date' }) as HTMLInputElement;
  const dueInput = el('input', { class: 'input', type: 'date' }) as HTMLInputElement;
  const estInput = el('input', { class: 'input', type: 'number', min: '0', step: '0.5', placeholder: '例如 4' }) as HTMLInputElement;

  // 标签多选
  const labelWrap = el('div', { class: 'label-picker new-card-labels' });
  const picked = new Set<number>();
  if (!opts.labels.length) {
    labelWrap.append(el('span', { class: 'muted', text: '项目还没有标签' }));
  }
  for (const l of opts.labels) {
    const row = el('label', { class: 'check-row check-row-sm' });
    const cb = el('input', { type: 'checkbox' }) as HTMLInputElement;
    cb.addEventListener('change', () => {
      if (cb.checked) picked.add(l.id);
      else picked.delete(l.id);
    });
    row.append(cb, el('span', { class: 'label-dot', style: `background:${l.color}` }), el('span', { text: l.name }));
    labelWrap.append(row);
  }

  // 里程碑 / 版本（异步补齐选项）
  const msSel = selectBox([{ value: '', text: '不关联' }], '');
  const vSel = selectBox([{ value: '', text: '不关联' }], '');
  void loadMeta();

  async function loadMeta(): Promise<void> {
    const [ms, vs] = await Promise.all([
      api<MilestoneDto[]>(`/projects/${opts.projectKey}/milestones`).catch(() => [] as MilestoneDto[]),
      api<VersionDto[]>(`/projects/${opts.projectKey}/releases`).catch(() => [] as VersionDto[]),
    ]);
    for (const m of ms) msSel.append(el('option', { value: String(m.id), text: m.name }));
    for (const v of vs) vSel.append(el('option', { value: String(v.id), text: v.name }));
  }

  const main = el('div', { class: 'new-card-main' });
  main.append(formField('标题', titleInput), formField('描述', wys.root));

  const side = el('div', { class: 'new-card-side' });
  side.append(
    formField('指派人', assigneeSel),
    formField('优先级', prioSel),
    formField('开始日期', startInput),
    formField('截止日期', dueInput),
    formField('估算工时（小时）', estInput),
    formField('标签', labelWrap),
    formField('里程碑', msSel),
    formField('版本', vSel),
  );

  const grid = el('div', { class: 'new-card-grid' });
  grid.append(main, side);

  const foot = el('div', { class: 'modal-actions new-card-foot' });
  const hint = el('span', { class: 'muted new-card-hint', text: `${opts.columnName} · Ctrl/⌘ + Enter 快速创建` });
  const cancel = el('button', { class: 'btn btn-ghost', type: 'button', text: '取消' });
  const ok = el('button', { class: 'btn btn-primary', type: 'button', text: '创建卡片' });
  const spacer = el('span', { class: 'new-card-spacer' });
  foot.append(hint, spacer, cancel, ok);

  let busy = false;
  async function submit(): Promise<void> {
    if (busy) return;
    const title = titleInput.value.trim();
    if (!title) {
      toast('请先填写卡片标题', 'error');
      titleInput.focus();
      return;
    }
    busy = true;
    ok.disabled = true;
    ok.textContent = '创建中…';
    try {
      await api(`/columns/${opts.columnId}/cards`, {
        method: 'POST',
        body: {
          title,
          description: wys.getMarkdown(),
          priority: prioSel.value,
          assignee_id: assigneeSel.value ? Number(assigneeSel.value) : null,
          start_date: startInput.value || null,
          due_date: dueInput.value || null,
          estimate_hours: estInput.value === '' ? null : Number(estInput.value),
          milestone_id: msSel.value ? Number(msSel.value) : null,
          version_id: vSel.value ? Number(vSel.value) : null,
          label_ids: Array.from(picked),
        },
      });
      closeModal();
      toast('卡片已创建', 'success');
      await opts.onCreated();
    } catch (e) {
      toast(errMsg(e), 'error');
      busy = false;
      ok.disabled = false;
      ok.textContent = '创建卡片';
    }
  }

  cancel.addEventListener('click', () => closeModal());
  ok.addEventListener('click', () => void submit());
  titleInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      void submit();
    }
  });
  const onKey = (e: KeyboardEvent): void => {
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
      e.preventDefault();
      void submit();
    }
  };
  document.addEventListener('keydown', onKey, true);

  openModal({
    title: `新建卡片 · ${opts.columnName}`,
    body: grid,
    footer: foot,
    width: '880px',
    onClose: () => {
      document.removeEventListener('keydown', onKey, true);
      wys.destroy();
    },
  });
  setTimeout(() => titleInput.focus(), 30);
}
