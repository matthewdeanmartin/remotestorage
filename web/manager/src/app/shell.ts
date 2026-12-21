import { Component, Type, computed, effect, inject, signal } from '@angular/core';
import { NgComponentOutlet } from '@angular/common';
import { FormsModule } from '@angular/forms';
import { ManagerState, VIEWS } from './state';
import { JoinCard } from './join';

/** Each page is its own chunk, fetched the first time it is opened. */
const PAGES: Record<string, () => Promise<Type<unknown>>> = {
  launcher: () => import('./pages/launcher').then(m => m.LauncherPage),
  files: () => import('./pages/documents').then(m => m.DocumentsPage),
  apps: () => import('./pages/apps').then(m => m.AppsPage),
  account: () => import('./pages/account').then(m => m.AccountPage),
  developer: () => import('./pages/developer').then(m => m.DeveloperPage),
  trash: () => import('./pages/trash').then(m => m.TrashPage),
  activity: () => import('./pages/activity').then(m => m.ActivityPage),
  admin: () => import('./pages/accounts').then(m => m.AccountsPage),
  health: () => import('./pages/health').then(m => m.HealthPage),
  settings: () => import('./pages/settings').then(m => m.SettingsPage),
};

@Component({
  selector: 'household-manager',
  imports: [FormsModule, NgComponentOutlet, JoinCard],
  template: `
<header class="topbar"><a class="brand" href="/"><span class="mark">{{ s.name().slice(0,1).toUpperCase() }}</span> {{ s.name() }} <span class="brand-light">/ storage</span></a><span class="local-badge"><i></i> Local server</span></header>
@if (!s.ready()) { <main class="auth-card"><p>Opening your household storage…</p></main> }
@else if (!s.me()) {
  <main class="auth-layout"><div class="intro"><span class="eyebrow">YOUR DATA, AT HOME</span><h1>A little space.<br>A shared home.</h1><p>Manage your documents, connected apps, and household accounts in one place.</p><div class="intro-note">Independent of the apps that use your storage.</div></div>
  @if (s.joining() && !s.setup()) {<rs-join />} @else {
  <section class="auth-card"><span class="eyebrow">{{ s.setup() ? 'FIRST-TIME SETUP' : 'WELCOME BACK' }}</span><h2>{{ s.setup() ? 'Create your administrator' : 'Sign in to your storage' }}</h2><p>{{ s.setup() ? 'This account can manage everyone’s storage and server accounts.' : 'Use your household username and password.' }}</p>
    <form (ngSubmit)="signIn()" #authForm="ngForm"><label>Username<input aria-label="Username" name="username" [(ngModel)]="username" pattern="[a-z0-9-]{1,32}" autocomplete="username" required><small>Lowercase letters, numbers, or hyphens.</small></label><label>Password<input aria-label="Password" name="password" [(ngModel)]="password" type="password" [minlength]="s.setup() ? 4 : 1" [attr.autocomplete]="s.setup() ? 'new-password' : 'current-password'" required><small>{{ s.setup() ? '4 characters or longer. No complexity rules.' : 'Your password stays on your household server.' }}</small></label><button class="primary full" [disabled]="s.busy() || !authForm.valid">{{ s.busy() ? 'Please wait…' : s.setup() ? 'Create administrator' : 'Sign in' }}</button></form>
    @if (!s.setup() && s.mastodon()) {<a class="mastodon" href="/auth/mastodon?next=%2Fmanager">Sign in with household Mastodon</a>}
    @if (s.error()) {<p class="message error" role="alert">{{ s.error() }}</p>}@if (s.notice()) {<p class="message" role="status">{{ s.notice() }}</p>}
  </section>}</main>
} @else {
<div class="workspace"><aside><div class="person"><span class="avatar">{{ s.me()!.username.slice(0,1).toUpperCase() }}</span><div><strong>{{ s.me()!.username }}</strong><small>{{ s.me()!.admin ? 'Administrator' : 'Household member' }}</small></div></div>
<nav aria-label="Manager sections">
  @for (v of member; track v.id) {<button [attr.aria-label]="v.label" [class.active]="s.view()===v.id" (click)="s.navigate(v.id)">{{ v.icon }} <span>{{ v.label }}</span></button>}
  @if (s.me()!.admin) {<div class="nav-label">SERVER ADMINISTRATION</div>
  @for (v of admin; track v.id) {<button [attr.aria-label]="v.label" [class.active]="s.view()===v.id" (click)="s.navigate(v.id)">{{ v.icon }} <span>{{ v.label }}</span></button>}}
</nav><div class="sidebar-bottom"><a href="/demo">Open sync demo ↗</a><button (click)="s.signOut()" [disabled]="s.busy()">Sign out</button></div></aside>
<main class="content"><div class="page-heading"><div><span class="eyebrow">HOUSEHOLD STORAGE</span><h1>{{ s.current().title }}</h1></div>@if (s.me()!.admin && s.current().stats) {<label class="target">Viewing storage for<select aria-label="Viewing storage for" [ngModel]="s.target()" (ngModelChange)="s.changeTarget($event)" [disabled]="s.busy()">@for (person of s.people(); track person.username) {<option [value]="person.username">{{ person.username }}</option>}</select></label>}</div>
@if (s.error()) {<p class="message error" role="alert">{{ s.error() }}</p>}@if (s.notice()) {<p class="message" role="status">{{ s.notice() }}</p>}
@if (s.current().stats) {<section class="stats"><div><span>STORAGE USED</span><strong>{{ s.size(s.summary()?.used || 0) }} <small>of {{ s.size(s.summary()?.quota || 0) }}</small></strong></div><div><span>DOCUMENTS</span><strong>{{ s.summary()?.documents?.length || 0 }}</strong></div><div><span>CONNECTED APPS</span><strong>{{ s.summary()?.grants?.length || 0 }}</strong></div></section>}
@if (failed()) {<section class="panel padded"><h2>This page did not load</h2><p>The board may be busy or the Wi-Fi link weak. Your data is unaffected.</p><button class="primary" (click)="load(s.view())">Try again</button></section>}
@else if (page(); as component) {<ng-container *ngComponentOutlet="component" />}
@else {<p class="muted">Loading…</p>}
<footer>Your data lives here. Your apps connect to it. <span>remoteStorage · household edition</span></footer></main></div>
}`,
})
export class Shell {
  s = inject(ManagerState);
  username = ''; password = '';
  page = signal<Type<unknown> | null>(null);
  failed = signal(false);
  member = VIEWS.filter(v => !v.admin);
  admin = VIEWS.filter(v => v.admin);
  private wanted = computed(() => (this.s.me() && this.s.allowed(this.s.view()) ? this.s.view() : 'launcher'));

  constructor() {
    effect(() => { const id = this.wanted(); if (this.s.me()) void this.load(id); });
  }

  async load(id: string) {
    this.failed.set(false); this.page.set(null);
    try {
      const component = await PAGES[id]();
      if (this.wanted() === id) this.page.set(component);
    } catch {
      this.failed.set(true);
    }
  }

  signIn() { this.s.signIn(this.username, this.password, () => { this.password = ''; }); }
}
