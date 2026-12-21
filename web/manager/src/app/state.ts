import { Injectable, signal } from '@angular/core';

export interface Person { username: string; admin: boolean; quota: number; used: number; mastodon: string | null }
export interface Identity { username: string; admin: boolean; csrf: string; storage_address: string }
export interface StoredFile { path: string; content_type: string; length: number; version: string; modified: number }
export interface LaunchApp { id?: string; name: string; url: string; launch_url: string }
export interface LauncherList { account: string; apps: LaunchApp[]; demo: LaunchApp; author: LaunchApp }
export interface Grant { id: string; client: string; scopes: string[]; expires: number; created?: number; developer?: boolean; last_used?: number | null }
export interface Summary { username: string; used: number; quota: number; documents: StoredFile[]; sessions: number; grants: Grant[]; history?: { count: number; seconds: number } }
export interface Revision { path: string; version: string; length: number; archived: number }

/** The manager's pages, in navigation order. `admin` pages are hidden from members. */
export interface View { id: string; label: string; icon: string; title: string; admin?: boolean; stats?: boolean }
export const VIEWS: View[] = [
  { id: 'launcher', label: 'App launcher', icon: '↗', title: 'Launch your apps', stats: true },
  { id: 'files', label: 'Documents', icon: '▤', title: 'Your documents', stats: true },
  { id: 'apps', label: 'Connected apps', icon: '⇄', title: 'Connected apps', stats: true },
  { id: 'account', label: 'Account & security', icon: '◎', title: 'Account & security', stats: true },
  { id: 'trash', label: 'Trash', icon: '♻', title: 'Trash', stats: true },
  { id: 'developer', label: 'Developer', icon: '⌘', title: 'Build an app' },
  { id: 'admin', label: 'Household accounts', icon: '▦', title: 'Household accounts', admin: true, stats: true },
  { id: 'health', label: 'Server health', icon: '♥', title: 'Server health', admin: true },
  { id: 'activity', label: 'Activity', icon: '☰', title: 'Household activity', admin: true },
  { id: 'settings', label: 'Household settings', icon: '⚙', title: 'Household settings', admin: true },
];

/**
 * Shared state and the API client. Pages read signals from here and call
 * `perform` for anything that talks to the server, so busy/error/notice
 * handling is the same everywhere.
 */
@Injectable({ providedIn: 'root' })
export class ManagerState {
  ready = signal(false); setup = signal(false); mastodon = signal(false); name = signal('Household');
  me = signal<Identity | null>(null); view = signal('launcher');
  summary = signal<Summary | null>(null); people = signal<Person[]>([]); history = signal<Revision[]>([]);
  launchers = signal<LauncherList | null>(null);
  busy = signal(false); error = signal(''); notice = signal(''); target = signal('');
  /** An invite link was opened (`#/join?invite=...`). */
  joining = signal(location.hash.startsWith('#/join'));

  constructor() {
    this.view.set(this.fromHash());
    addEventListener('hashchange', () => this.show(this.fromHash()));
    void this.perform(() => this.initialize());
  }

  // ---- navigation (hash routes: the server serves one page) ----
  private fromHash(): string { return location.hash.replace(/^#\/?/, '') || 'launcher'; }
  allowed(id: string): boolean { const v = VIEWS.find(v => v.id === id); return !!v && (!v.admin || !!this.me()?.admin); }
  current(): View { return VIEWS.find(v => v.id === this.view()) ?? VIEWS[0]; }
  navigate(id: string) { if (location.hash !== `#/${id}`) location.hash = `/${id}`; this.show(id); }
  private show(id: string) { this.view.set(VIEWS.some(v => v.id === id) ? id : 'launcher'); this.notice.set(''); this.error.set(''); }

  // ---- API ----
  async api<T>(path: string, init: RequestInit = {}): Promise<T> {
    const headers = new Headers(init.headers);
    if (init.method && init.method !== 'GET') headers.set('X-CSRF-Token', this.me()?.csrf || '');
    const response = await fetch(`/manage/${path}`, { ...init, headers });
    const data = await response.json();
    if (!response.ok) { if (response.status === 401) this.me.set(null); throw Error(data.error || `Request failed (${response.status})`); }
    return data as T;
  }
  post<T>(path: string, data: unknown = {}): Promise<T> {
    return this.api<T>(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data) });
  }
  /** `path?user=<target>` for endpoints that act on the selected account. */
  forTarget(path: string, extra: Record<string, string> = {}): string {
    return `${path}?${new URLSearchParams({ user: this.target(), ...extra })}`;
  }
  async perform(work: () => Promise<void>) {
    if (this.busy()) return;
    this.busy.set(true); this.error.set(''); this.notice.set('');
    try { await work(); } catch (e) { this.error.set(e instanceof Error ? e.message : 'Something went wrong.'); }
    finally { this.busy.set(false); this.ready.set(true); }
  }

  // ---- session ----
  async initialize() {
    const state = await this.api<{ setup_required: boolean; mastodon: boolean; name?: string }>('status');
    this.setup.set(state.setup_required); this.mastodon.set(state.mastodon); this.name.set(state.name || 'Household');
    if (!state.setup_required) {
      try { await this.loadIdentity(); } catch (error) { if (this.me()) throw error; }
    }
  }
  async loadIdentity() {
    this.launchers.set(null); this.history.set([]); this.summary.set(null);
    const me = await this.api<Identity>('me'); this.me.set(me);
    if (!this.allowed(this.view())) this.navigate('launcher');
    await this.chooseTarget(me.username);
  }
  signIn(username: string, password: string, done: () => void) {
    void this.perform(async () => {
      await this.post(this.setup() ? 'setup' : 'login', { username, password });
      done(); this.setup.set(false); await this.loadIdentity();
    });
  }
  signOut() { void this.perform(async () => { await this.post('logout'); this.me.set(null); this.summary.set(null); this.target.set(''); }); }

  // ---- the account being viewed ----
  async refresh() {
    this.history.set((await this.api<{ revisions: Revision[] }>(this.forTarget('history'))).revisions);
    this.summary.set(await this.api<Summary>(this.forTarget('summary')));
    await this.loadLaunchers();
    if (this.me()?.admin) this.people.set((await this.api<{ users: Person[] }>('users')).users);
  }
  async loadLaunchers() { this.launchers.set(await this.api<LauncherList>(this.forTarget('launchers'))); }
  async chooseTarget(name: string) { this.target.set(name); await this.refresh(); }
  changeTarget(name: string) { void this.perform(() => this.chooseTarget(name)); }

  // ---- helpers ----
  size(value: number): string {
    if (value < 1024) return `${value} B`;
    if (value < 1048576) return `${(value / 1024).toFixed(1)} KiB`;
    if (value < 1073741824) return `${(value / 1048576).toFixed(1)} MiB`;
    if (value < 1099511627776) return `${(value / 1073741824).toFixed(1)} GiB`;
    return `${(value / 1099511627776).toFixed(1)} TiB`;
  }
  documentUrl(path: string) { return `/manage/document?${new URLSearchParams({ user: this.target(), path })}`; }
}
