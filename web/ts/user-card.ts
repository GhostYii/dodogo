// DoDoGo 用户悬浮卡片：鼠标悬停在头像/昵称上时弹出，样式参考 bilibili 的用户卡片
import { api } from './api';
import { avatar, el, fmtDate } from './util';

export interface UserCardInfo {
  id: number;
  username: string;
  displayName: string;
  avatarPath?: string | null;
  role: string;
  createdAt: string;
  projectRole?: string | null;
  projectJoinedAt?: string | null;
}

const SHOW_DELAY = 220;
const HIDE_DELAY = 160;

const cache = new Map<number, UserCardInfo>();
const pending = new Map<number, Promise<UserCardInfo | null>>();

let card: HTMLElement | null = null;
let cardUserId = 0;
let showTimer: number | undefined;
let hideTimer: number | undefined;

function systemRoleLabel(role: string): string {
  switch (role) {
    case 'system_admin':
      return '系统管理员';
    case 'admin':
      return '管理员';
    default:
      return '普通用户';
  }
}

function projectRoleLabel(role?: string | null): string {
  switch (role) {
    case 'owner':
      return '项目所有者';
    case 'admin':
      return '项目管理员';
    case 'member':
      return '项目成员';
    case 'viewer':
      return '观察者';
    default:
      return '非项目成员';
  }
}

function projectKey(): string | undefined {
  return document.body.dataset.projectKey || undefined;
}

async function loadUser(id: number): Promise<UserCardInfo | null> {
  const hit = cache.get(id);
  if (hit) return hit;
  const inflight = pending.get(id);
  if (inflight) return inflight;
  const key = projectKey();
  const url = key ? `/users/${id}?project=${encodeURIComponent(key)}` : `/users/${id}`;
  const p = api<UserCardInfo>(url)
    .then((u) => {
      cache.set(id, u);
      pending.delete(id);
      return u;
    })
    .catch(() => {
      pending.delete(id);
      return null;
    });
  pending.set(id, p);
  return p;
}

function row(label: string, value: string): HTMLElement {
  return el('div', { class: 'uc-row' }, [
    el('span', { class: 'uc-label', text: label }),
    el('span', { class: 'uc-value', text: value }),
  ]);
}

function buildCard(u: UserCardInfo): HTMLElement {
  const box = el('div', { class: 'user-card' });
  const head = el('div', { class: 'uc-head' }, [
    avatar(
      { id: u.id, avatarPath: u.avatarPath, displayName: u.displayName, username: u.username },
      'lg',
    ),
    el('div', { class: 'uc-head-main' }, [
      el('div', { class: 'uc-name', text: u.displayName || u.username }),
      el('div', { class: 'uc-username', text: '@' + u.username }),
    ]),
  ]);
  const badges = el('div', { class: 'uc-badges' }, [
    el('span', { class: 'uc-badge', text: systemRoleLabel(u.role) }),
    el('span', {
      class: 'uc-badge' + (u.projectRole ? ' uc-badge-project' : ''),
      text: projectRoleLabel(u.projectRole),
    }),
  ]);
  const rows = el('div', { class: 'uc-rows' }, [
    row('加入项目', u.projectJoinedAt ? fmtDate(u.projectJoinedAt) : '—'),
    row('注册时间', fmtDate(u.createdAt)),
  ]);
  box.append(head, badges, rows);
  box.addEventListener('mouseenter', () => {
    if (hideTimer) window.clearTimeout(hideTimer);
  });
  box.addEventListener('mouseleave', () => scheduleHide());
  return box;
}

function place(anchor: HTMLElement, node: HTMLElement): void {
  const r = anchor.getBoundingClientRect();
  const width = node.offsetWidth || 300;
  const height = node.offsetHeight || 190;
  let left = r.left;
  if (left + width > window.innerWidth - 12) left = window.innerWidth - width - 12;
  left = Math.max(12, left);
  let top = r.bottom + 8;
  if (top + height > window.innerHeight - 12) {
    top = r.top - height - 8;
    if (top < 12) top = 12;
  }
  node.style.left = `${Math.round(left)}px`;
  node.style.top = `${Math.round(top)}px`;
}

function scheduleHide(): void {
  if (hideTimer) window.clearTimeout(hideTimer);
  hideTimer = window.setTimeout(() => hideUserCard(), HIDE_DELAY);
}

export function hideUserCard(): void {
  if (showTimer) {
    window.clearTimeout(showTimer);
    showTimer = undefined;
  }
  if (hideTimer) {
    window.clearTimeout(hideTimer);
    hideTimer = undefined;
  }
  card?.remove();
  card = null;
  cardUserId = 0;
}

async function show(anchor: HTMLElement, userId: number): Promise<void> {
  if (card && cardUserId === userId) {
    place(anchor, card);
    return;
  }
  const u = await loadUser(userId);
  if (!u) return;
  hideUserCard();
  cardUserId = userId;
  card = buildCard(u);
  document.body.append(card);
  place(anchor, card);
  // 挂载后再校正一次位置（此时才有真实高度）
  requestAnimationFrame(() => {
    if (card) place(anchor, card);
  });
}

/**
 * 给头像/昵称挂上悬浮用户卡片。
 * @param anchor 触发元素
 * @param userId 目标用户 id
 */
export function attachUserCard(anchor: HTMLElement, userId: number): void {
  if (!userId) return;
  anchor.addEventListener('mouseenter', () => {
    if (hideTimer) window.clearTimeout(hideTimer);
    if (showTimer) window.clearTimeout(showTimer);
    showTimer = window.setTimeout(() => {
      showTimer = undefined;
      void show(anchor, userId);
    }, SHOW_DELAY);
  });
  anchor.addEventListener('mouseleave', () => {
    if (showTimer) {
      window.clearTimeout(showTimer);
      showTimer = undefined;
    }
    scheduleHide();
  });
}

// 页面滚动/点击时收起，避免卡片残留
window.addEventListener('scroll', () => hideUserCard(), true);
document.addEventListener('mousedown', () => hideUserCard());
