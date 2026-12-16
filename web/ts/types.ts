// 后端 API DTO 类型（与 models.rs / api-contract.md 对应）

export interface LabelDto {
  id: number;
  name: string;
  color: string;
}

export interface AssigneeDto {
  id: number;
  username: string;
  displayName: string;
  avatarPath: string | null;
}

export interface MemberDto {
  userId: number;
  username: string;
  displayName: string;
  avatarPath: string | null;
  role: string;
  joinedAt: string;
}

export interface CardSummary {
  id: number;
  no: number;
  number: string;
  title: string;
  columnId: number;
  position: number;
  priority: string;
  assignee: AssigneeDto | null;
  labelIds: number[];
  milestoneId: number | null;
  milestoneName: string | null;
  versionId: number | null;
  versionName: string | null;
  dueDate: string | null;
  checklistDone: number;
  checklistTotal: number;
  coverUrl: string | null;
  updatedAt: string;
}

export interface BoardDto {
  id: number;
  name: string;
  color: string;
  position: number;
  status: string;
}

export interface ColumnDto {
  id: number;
  name: string;
  position: number;
  color: string;
  wipLimit: number;
  isDone: boolean;
}

export interface BoardFull {
  board: BoardDto;
  columns: ColumnDto[];
  cards: CardSummary[];
  labels: LabelDto[];
  members: AssigneeDto[];
}

export interface CommentDto {
  id: number;
  userId: number;
  username: string;
  displayName: string;
  avatarPath: string | null;
  contentHtml: string;
  /** 顶级评论为 null；回复为所属顶级评论 id */
  parentId: number | null;
  /** 回复的目标用户（用于显示「回复 @某人」） */
  replyToUserId: number | null;
  replyToName: string | null;
  /** 该评论下的回复总数（顶级评论有意义） */
  replyCount: number;
  /** 回复数不超过 2 条时后端直接预加载 */
  replies?: CommentDto[];
  createdAt: string;
  updatedAt: string;
}

/** 评论回复分页结果 */
export interface ReplyPage {
  items: CommentDto[];
  total: number;
  page: number;
  pageSize: number;
}

export interface ChecklistItemDto {
  id: number;
  title: string;
  done: boolean;
}

export interface ChecklistDto {
  id: number;
  title: string;
  items: ChecklistItemDto[];
}

export interface AttachmentDto {
  id: number;
  fileName: string;
  fileSize: number;
  mimeType: string;
  uploaderId: number;
  uploaderName: string;
  createdAt: string;
}

export interface ActivityDto {
  id: number;
  userId: number | null;
  username: string | null;
  displayName: string | null;
  avatarPath: string | null;
  action: string;
  detail: string;
  createdAt: string;
}

export interface GitCommitDto {
  id: number;
  shortSha: string;
  authorName: string;
  message: string;
  committedAt: string | null;
  commitUrl: string;
  mrUrl: string;
}

export interface MilestoneDto {
  id: number;
  name: string;
  description: string;
  startDate: string | null;
  dueDate: string | null;
  status: string;
  color: string;
  totalCards: number;
  doneCards: number;
  percent: number;
}

export interface VersionDto {
  id: number;
  name: string;
  description: string;
  releaseDate: string | null;
  status: string;
  totalCards: number;
  doneCards: number;
  percent: number;
}

/** 里程碑/版本详情页中的关联卡片摘要。 */
export interface MetaCardDto {
  id: number;
  no: number;
  number: string;
  title: string;
  columnName: string;
  done: boolean;
  priority: string;
  dueDate: string | null;
}

export interface MilestoneDetailDto {
  id: number;
  name: string;
  description: string;
  startDate: string | null;
  dueDate: string | null;
  status: string;
  color: string;
  totalCards: number;
  doneCards: number;
  percent: number;
  cards: MetaCardDto[];
}

export interface VersionDetailDto {
  id: number;
  name: string;
  description: string;
  releaseDate: string | null;
  status: string;
  totalCards: number;
  doneCards: number;
  percent: number;
  cards: MetaCardDto[];
}

export interface CardDetail {
  id: number;
  no: number;
  number: string;
  title: string;
  description: string;
  descriptionHtml: string;
  columnId: number;
  columnName: string;
  boardId: number;
  priority: string;
  assignee: AssigneeDto | null;
  labels: LabelDto[];
  startDate: string | null;
  dueDate: string | null;
  estimateHours: number | null;
  milestone: MilestoneDto | null;
  version: VersionDto | null;
  status: string;
  createdBy: number;
  createdAt: string;
  updatedAt: string;
  comments: CommentDto[];
  /** 评论总数（含回复） */
  commentCount: number;
  checklists: ChecklistDto[];
  attachments: AttachmentDto[];
  activities: ActivityDto[];
  gitCommits: GitCommitDto[];
}

export interface ProjectDto {
  id: number;
  key: string;
  name: string;
  description: string;
  iconColor: string;
  iconPath: string;
  iconText: string;
  ownerId: number;
  status: string;
  role: string | null;
  createdAt: string;
}

export interface NotificationDto {
  id: number;
  type: string;
  title: string;
  body: string;
  link: string;
  read: boolean;
  createdAt: string;
}

export interface SearchItem {
  id: number;
  no: number;
  number: string;
  title: string;
  projectKey: string;
  projectName: string;
  boardName?: string;
  columnName?: string;
  updatedAt?: string;
}

export interface Me {
  id: number;
  username: string;
  displayName: string;
  avatarPath: string | null;
  role: string;
  email?: string;
}

/** 全局表格视图（仅所有者 / 管理员） */
export interface TableColumn {
  id: number;
  boardId: number;
  boardName: string;
  name: string;
  position: number;
  color: string;
  isDone: boolean;
}

export interface TableCard {
  id: number;
  no: number;
  number: string;
  title: string;
  boardId: number;
  boardName: string;
  columnId: number;
  columnName: string;
  columnColor: string;
  columnIsDone: boolean;
  priority: string;
  assignee: AssigneeDto | null;
  labelIds: number[];
  startDate: string | null;
  dueDate: string | null;
  estimateHours: number | null;
  milestoneId: number | null;
  milestoneName: string | null;
  versionId: number | null;
  versionName: string | null;
  status: string;
  createdAt: string;
  updatedAt: string;
}

export interface MetaRef {
  id: number;
  name: string;
}

export interface ProjectTable {
  projectKey: string;
  projectName: string;
  boards: BoardDto[];
  columns: TableColumn[];
  cards: TableCard[];
  members: AssigneeDto[];
  labels: LabelDto[];
  milestones: MetaRef[];
  versions: MetaRef[];
}
