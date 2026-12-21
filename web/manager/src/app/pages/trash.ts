import { Component, computed, inject } from '@angular/core';
import { ManagerState, Revision } from '../state';

/**
 * Recently deleted documents: the newest retained version of every path
 * that no longer exists. Built from version history, so it empties itself
 * as history expires.
 */
@Component({
  selector: 'rs-trash',
  template: `
<section class="panel"><div class="panel-heading"><div><h2>Recently deleted <span class="count">{{ deleted().length }}</span></h2>
<p>Deleted documents stay here while their history is kept: up to {{ keep() }}. Older ones are gone for good.</p></div>
@if (deleted().length) {<button class="danger" (click)="empty()" [disabled]="s.busy()">Empty trash</button>}</div>
<div class="table-wrap"><table><thead><tr><th>DOCUMENT</th><th>DELETED</th><th>SIZE</th><th>ACTIONS</th></tr></thead><tbody>
@for (r of deleted(); track r.path) {<tr><td><strong>{{r.path}}</strong>@if (versions(r.path) > 1) {<small> · {{versions(r.path)}} versions kept</small>}</td><td>{{ when(r.archived) }}</td><td>{{ s.size(r.length) }}</td>
<td class="actions"><button class="text-button" (click)="restore(r)" [disabled]="s.busy()" [attr.aria-label]="'Restore ' + r.path">Restore</button> <button class="danger-link" (click)="forget(r.path)" [disabled]="s.busy()" [attr.aria-label]="'Delete forever ' + r.path">Delete forever</button></td></tr>}
@empty {<tr><td colspan="4" class="empty"><span class="empty-icon">♻</span><h3>Trash is empty</h3><p>Documents deleted by you or your apps appear here for a while.</p></td></tr>}
</tbody></table></div></section>`,
})
export class TrashPage {
  s = inject(ManagerState);

  constructor() { void this.s.perform(() => this.s.refresh()); }

  /** Newest retained version of each path that is not live. */
  deleted = computed<Revision[]>(() => {
    const live = new Set((this.s.summary()?.documents ?? []).map(d => d.path));
    const newest = new Map<string, Revision>();
    for (const r of this.s.history()) {
      if (live.has(r.path)) continue;
      const seen = newest.get(r.path);
      if (!seen || r.archived >= seen.archived) newest.set(r.path, r);
    }
    return [...newest.values()].sort((a, b) => b.archived - a.archived);
  });

  versions(path: string) { return this.s.history().filter(r => r.path === path).length; }
  keep() {
    const h = this.s.summary()?.history;
    if (!h) return 'the household’s history limit';
    const days = Math.round(h.seconds / 86400);
    return `${h.count} versions per account, for ${days} ${days === 1 ? 'day' : 'days'}`;
  }
  when(seconds: number) { return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }); }

  restore(r: Revision) {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('restore'), { path: r.path, version: r.version, current_version: '' });
      await this.s.refresh(); this.s.notice.set(`${r.path} restored.`);
    });
  }
  forget(path: string) {
    if (!confirm(`Delete every kept version of ${path}? This cannot be undone.`)) return;
    void this.s.perform(async () => {
      await this.s.api(this.s.forTarget('history', { path }), { method: 'DELETE' });
      await this.s.refresh(); this.s.notice.set(`${path} deleted forever.`);
    });
  }
  empty() {
    if (!confirm('Delete every document in the trash forever? This cannot be undone.')) return;
    void this.s.perform(async () => {
      await this.s.api(this.s.forTarget('trash'), { method: 'DELETE' });
      await this.s.refresh(); this.s.notice.set('Trash emptied.');
    });
  }
}
