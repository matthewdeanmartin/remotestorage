import { Component, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState, Revision, StoredFile } from '../state';

@Component({
  selector: 'rs-documents',
  imports: [FormsModule],
  template: `
<section class="panel"><div class="panel-heading"><div><h2>Documents <span class="count">{{ s.summary()?.documents?.length || 0 }}</span></h2><p>Browse and manage storage without opening another app.</p></div><button class="primary" (click)="newDocument()" [disabled]="s.busy()">+ New document</button></div><div class="toolbar"><input aria-label="Search documents" placeholder="Search documents by path…" [(ngModel)]="search"></div>
<div class="table-wrap"><table><thead><tr><th>DOCUMENT</th><th>TYPE</th><th>SIZE</th><th>ACTIONS</th></tr></thead><tbody>@for(file of files();track file.path){<tr><td><button class="file-link" (click)="open(file)">{{ file.path }}</button></td><td class="muted">{{file.content_type}}</td><td>{{s.size(file.length)}}</td><td class="actions"><a [href]="s.documentUrl(file.path)" [attr.download]="file.path.split('/').pop()">Download</a><button class="danger-link" (click)="removeFile(file)" [disabled]="s.busy()">Delete</button></td></tr>} @empty {<tr><td colspan="4" class="empty"><span class="empty-icon">▤</span><h3>{{search ? 'No matching documents' : 'A fresh start'}}</h3><p>{{search ? 'Try another path or filename.' : 'Create a document, upload a file, or connect an app to start filling your space.'}}</p></td></tr>}</tbody></table></div>
<div class="upload"><div><h3>Bring a file from your device</h3><p>Files are private unless placed under public/.</p></div><label>Storage path <input [(ngModel)]="uploadPath" placeholder="files/example.txt"></label><label class="upload-button">Upload file<input type="file" (change)="upload($event)" [disabled]="s.busy()"></label></div></section>
@if(editor()){<section class="panel editor"><div class="panel-heading"><h2>{{version ? 'Edit document' : 'New document'}}</h2><button (click)="editor.set(false)">Close editor</button></div><form (ngSubmit)="save()" #editForm="ngForm"><div class="two-col"><label>Document path<input name="path" [(ngModel)]="editorPath" [readonly]="!!version" required></label><label>Content type<input name="mime" [(ngModel)]="contentType" [readonly]="binary()" required></label></div>@if(binary()){<p>This is a binary file. Use Download to open it on your device.</p>}@else{<label>Document content<textarea name="content" [(ngModel)]="editorText" rows="12" spellcheck="false"></textarea></label><button class="primary" [disabled]="s.busy() || !editForm.valid">Save document</button>}</form></section>}
<section class="panel padded" aria-label="Version history">
<h2>Version history and recovery</h2>
<p>Previous versions, including deleted files, are kept for a while, within the household’s history limits and your quota in historical bytes. Older versions expire first.</p>
@for (revision of s.history(); track revision.version) {
<div><strong>{{revision.path}}</strong> — {{s.size(revision.length)}}
<button (click)="restoreRevision(revision)" [disabled]="s.busy()">Restore revision</button></div>
}
@if (s.history().length) { <button (click)="purgeHistory()" [disabled]="s.busy()">Discard all history</button> }
</section>`,
})
export class DocumentsPage {
  s = inject(ManagerState);
  editor = signal(false); binary = signal(false);
  version = ''; editorPath = ''; editorText = ''; contentType = 'text/plain; charset=utf-8'; search = ''; uploadPath = '';

  files() { return (this.s.summary()?.documents || []).filter(d => d.path.toLowerCase().includes(this.search.toLowerCase())); }
  newDocument() { this.editorPath = 'notes/new.txt'; this.editorText = ''; this.contentType = 'text/plain; charset=utf-8'; this.version = ''; this.binary.set(false); this.editor.set(true); }
  open(file: StoredFile) {
    void this.s.perform(async () => {
      const response = await fetch(this.s.documentUrl(file.path));
      if (!response.ok) throw Error('Could not open document.');
      this.editorPath = file.path; this.contentType = file.content_type; this.version = response.headers.get('ETag') || '';
      const editable = /^(text\/|application\/(json|ld\+json|xml))/.test(file.content_type);
      this.binary.set(!editable); this.editorText = editable ? await response.text() : ''; this.editor.set(true);
    });
  }
  async write(path: string, body: BodyInit, contentType: string, version: string) {
    const response = await fetch(this.s.documentUrl(path), { method: 'PUT', headers: { 'Content-Type': contentType, 'X-CSRF-Token': this.s.me()!.csrf, ...(version ? { 'If-Match': version } : { 'If-None-Match': '*' }) }, body });
    if (!response.ok) throw Error((await response.json()).error);
    this.version = response.headers.get('ETag') || '';
    await this.s.refresh(); this.s.notice.set('Document saved.');
  }
  save() { void this.s.perform(() => this.write(this.editorPath, this.editorText, this.contentType, this.version)); }
  removeFile(file: StoredFile) {
    if (!confirm(`Delete ${file.path}?`)) return;
    void this.s.perform(async () => {
      await this.s.api(this.s.documentUrl(file.path).replace('/manage/', ''), { method: 'DELETE', headers: { 'If-Match': `"${file.version}"` } });
      await this.s.refresh(); this.editor.set(false); this.s.notice.set('Document deleted.');
    });
  }
  upload(event: Event) {
    const input = event.target as HTMLInputElement; const file = input.files?.[0]; if (!file) return;
    void this.s.perform(async () => { await this.write(this.uploadPath || `files/${file.name}`, file, file.type || 'application/octet-stream', ''); input.value = ''; });
  }
  restoreRevision(revision: Revision) {
    if (!confirm('Restore this revision? The current document will become history.')) return;
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('restore'), { ...revision, current_version: this.s.summary()?.documents.find(d => d.path === revision.path)?.version || '' });
      await this.s.refresh(); this.s.notice.set('Revision restored.');
    });
  }
  purgeHistory() {
    if (!confirm('Permanently discard all retained revisions for this account?')) return;
    void this.s.perform(async () => {
      await this.s.api(this.s.forTarget('history'), { method: 'DELETE' });
      await this.s.refresh(); this.s.notice.set('History discarded. Offline maintenance reclaims the files.');
    });
  }
}
