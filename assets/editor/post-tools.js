/*!
 * Mission Control's post editor extras. GPL-2.0-or-later.
 *
 * Ignite's form is generic, so the parts of WordPress's `post` that it has no field for are
 * made here, from what `GET /mc-admin/admin-ajax?action=mc-editor-context` answers (see
 * `mission_control::admin::post_tools`). `editor.js` loads this script on a post type's form
 * (one with the `slug` and `status` fields). Nothing changes until the user does, so the
 * panel's unsaved changes alert stays quiet on an unchanged form; without this script the form
 * shows as Ignite renders it. Every value from the server is set as text or as an attribute,
 * never as HTML, except the Permalink line, which the server escapes as WordPress's
 * `get_sample_permalink_html` does.
 *
 * - **New screens** (`/mc-admin/<type>/new`): the Author select shows the current user, and a
 *   field group's default value fills its field when the field is still empty, as WordPress's
 *   Add New screen and ACF do. A form shown again after a refused save keeps what was typed.
 * - **Preview** (a draft or pending post): the button at the top of the Publish box, which opens
 *   the preview (`/?p=<id>&preview=true`) in a window of its own, `wp-preview-<id>`.
 * - **Revisions** (a type that supports them): a box under the main column that lists the saved
 *   revisions with their age, date and author. A link opens one in a read-only dialog (its
 *   title, content in a sandboxed frame, and excerpt). Restoring a revision is not offered.
 * - **The Permalink line** under the title, as `post.js`'s `editPermalink` works: "Permalink:
 *   <link> Edit". Edit turns the slug into a text box with OK and Cancel (and hides View while
 *   editing); Enter or OK asks the server for the line with the new slug
 *   (`action=sample-permalink`) without saving the post; Escape or Cancel puts the slug back;
 *   OK with an unchanged slug is Cancel. The form's own slug field is kept in step, so the next
 *   save uses the slug.
 */
(function () {
  'use strict';

  var api = window.mcEditor = window.mcEditor || {};
  if (api.postTools) {
    return;
  }
  api.postTools = true;

  var ADMIN = '/mc-admin';

  function fieldOf(name) {
    return document.querySelector('[data-ignite-field="' + name + '"]');
  }

  function inputOf(name) {
    var field = fieldOf(name);
    return field && field.querySelector('[name="' + name + '"]');
  }

  function el(tag, attributes, text) {
    var node = document.createElement(tag);
    Object.keys(attributes || {}).forEach(function (name) {
      node.setAttribute(name, attributes[name]);
    });
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  /** Tells the form (and the panel's alert) that `element`'s value changed. */
  function changed(element) {
    element.dispatchEvent(new Event('input', { bubbles: true }));
    element.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function csrfToken() {
    var input = document.querySelector('input[name="_token"]');
    return input ? input.value : '';
  }

  /** The screen: `/mc-admin/<type>/new`, `/mc-admin/<type>/<id>/edit`, or the form shown again. */
  function screen() {
    var match = /^\/mc-admin\/([a-z0-9_-]+)\/(new|\d+)(?:\/edit)?\/?$/.exec(window.location.pathname);
    if (match) {
      return { type: match[1], id: match[2] === 'new' ? '' : match[2], isNew: match[2] === 'new' };
    }
    // The create form shown again after a refused save: `POST /mc-admin/<type>`.
    match = /^\/mc-admin\/([a-z0-9_-]+)\/?$/.exec(window.location.pathname);
    return match ? { type: match[1], id: '', isNew: false } : null;
  }

  function readJson(response) {
    var type = response.headers.get('Content-Type') || '';
    if (!response.ok || type.indexOf('application/json') === -1) {
      throw new Error('The editor data could not be read (' + response.status + ').');
    }
    return response.json();
  }

  // -------------------------------------------------------------------------------------------
  // The defaults of a new post, and the Author select

  /** Fills `name` with `value` when the field is still empty; true when it did. */
  function fillDefault(name, value) {
    var field = fieldOf(name);
    if (!field) {
      return false;
    }
    var control = field.querySelector('[name="' + name + '"]');
    if (!control) {
      return false;
    }
    if (control.type === 'checkbox') {
      var on = ['1', 'true', 'on'].indexOf(String(value)) !== -1;
      if (control.checked || !on) {
        return false;
      }
      control.checked = true;
      changed(control);
      return true;
    }
    if (control.type === 'radio') {
      var radios = field.querySelectorAll('input[type="radio"][name="' + name + '"]');
      var any = Array.prototype.some.call(radios, function (radio) {
        return radio.checked;
      });
      if (any) {
        return false;
      }
      return Array.prototype.some.call(radios, function (radio) {
        if (radio.value === String(value)) {
          radio.checked = true;
          changed(radio);
          return true;
        }
        return false;
      });
    }
    if (control.tagName === 'SELECT') {
      if (control.value !== '' && control.selectedIndex > 0) {
        return false;
      }
      var option = Array.prototype.find.call(control.options, function (candidate) {
        return candidate.value === String(value);
      });
      if (!option) {
        return false;
      }
      control.value = option.value;
      changed(control);
      return true;
    }
    if (control.value !== '') {
      return false;
    }
    control.value = String(value);
    changed(control);
    return true;
  }

  function newScreen(context) {
    // WordPress's Author box starts on the user who is writing the post.
    var author = inputOf('author');
    if (author && author.tagName === 'SELECT' && context.user && (author.value === '' ||
      author.selectedIndex <= 0)) {
      var mine = Array.prototype.find.call(author.options, function (option) {
        return option.value === String(context.user.id);
      });
      if (mine) {
        author.value = mine.value;
        changed(author);
      }
    }
    var defaults = context.defaults || {};
    Object.keys(defaults).forEach(function (name) {
      fillDefault(name, defaults[name]);
    });
  }

  // -------------------------------------------------------------------------------------------
  // Preview

  function previewButton(post) {
    if (!post.preview_url) {
      return;
    }
    var status = fieldOf('status');
    if (!status || document.getElementById('post-preview')) {
      return;
    }
    var wrap = el('div', { id: 'minor-publishing-actions', 'class': 'mc-preview' });
    var link = el('a', {
      href: post.preview_url,
      id: 'post-preview',
      target: 'wp-preview-' + post.id,
      rel: 'noopener',
      'class': 'ig-btn ig-btn-outline'
    }, 'Preview');
    link.appendChild(el('span', { 'class': 'screen-reader-text' }, ' (opens in a new tab)'));
    wrap.appendChild(link);
    status.parentNode.insertBefore(wrap, status);
  }

  // -------------------------------------------------------------------------------------------
  // Revisions

  function revisionDialog(post, item) {
    var dialog = el('dialog', {
      'class': 'mc-media-dialog mc-revision-dialog',
      'aria-labelledby': 'mc-revision-title'
    });
    var header = el('div', { 'class': 'mc-media-header' });
    header.appendChild(el('h2', { id: 'mc-revision-title' }, 'Revision'));
    var close = el('button', {
      type: 'button', 'class': 'mc-media-close', 'aria-label': 'Close dialog'
    }, '×');
    close.addEventListener('click', function () {
      dialog.close();
    });
    header.appendChild(close);
    dialog.appendChild(header);
    var body = el('div', { 'class': 'mc-revision-body' });
    body.appendChild(el('p', { role: 'status' }, 'Loading…'));
    dialog.appendChild(body);
    dialog.addEventListener('close', function () {
      dialog.remove();
    });
    document.body.appendChild(dialog);
    dialog.showModal();
    window.fetch(ADMIN + '/admin-ajax?action=get-revision&post=' + encodeURIComponent(post.id) +
      '&revision=' + encodeURIComponent(item.id), {
      credentials: 'same-origin',
      headers: { Accept: 'application/json' }
    }).then(readJson).then(function (revision) {
      body.textContent = '';
      body.appendChild(el('p', { 'class': 'mc-revision-meta' },
        revision.author + ', ' + revision.date));
      body.appendChild(el('h3', {}, revision.title || '(no title)'));
      // The content is the post's HTML: shown in a frame that runs no script and has no
      // access to the admin.
      body.appendChild(el('iframe', {
        'class': 'mc-revision-content',
        title: 'Revision content',
        sandbox: '',
        srcdoc: revision.content || ''
      }));
      if (revision.excerpt) {
        body.appendChild(el('h3', {}, 'Excerpt'));
        body.appendChild(el('p', {}, revision.excerpt));
      }
    }).catch(function (error) {
      body.textContent = '';
      body.appendChild(el('p', { role: 'alert' }, error.message));
    });
  }

  function revisionsBox(post) {
    if (!post.revisions) {
      return;
    }
    var title = fieldOf('title') || fieldOf('slug');
    var column = title && title.closest('.lg\\:col-span-2');
    if (!column || document.getElementById('revisionsdiv')) {
      return;
    }
    var card = el('section', { 'class': 'ig-card grid min-w-0 gap-5 mc-revisions', id: 'revisionsdiv' });
    var header = el('header');
    header.appendChild(el('h2', { 'class': 'm-0' }, 'Revisions'));
    card.appendChild(header);
    if (!post.revisions.length) {
      card.appendChild(el('p', { 'class': 'm-0 text-sm' }, 'There are no revisions yet.'));
    } else {
      var list = el('ul', { 'class': 'post-revisions mc-revision-list' });
      post.revisions.forEach(function (item) {
        var row = el('li');
        var link = el('a', { href: '#revision-' + item.id, 'data-revision': item.id },
          item.ago + ' ago (' + item.date + ')');
        link.addEventListener('click', function (event) {
          event.preventDefault();
          revisionDialog(post, item);
        });
        row.appendChild(el('span', { 'class': 'mc-revision-author' }, item.author + ', '));
        row.appendChild(link);
        list.appendChild(row);
      });
      card.appendChild(list);
    }
    column.appendChild(card);
  }

  // -------------------------------------------------------------------------------------------
  // The Permalink line

  function permalinkLine(context) {
    var post = context.post;
    if (!post || !post.permalink_html) {
      return;
    }
    var title = fieldOf('title');
    var slug = inputOf('slug');
    if (!title || !slug || document.getElementById('edit-slug-box')) {
      return;
    }
    var box = el('div', { id: 'edit-slug-box', 'class': 'mc-permalink' });
    box.innerHTML = post.permalink_html;
    var live = el('p', { 'class': 'screen-reader-text', role: 'status', 'aria-live': 'polite' });
    box.appendChild(live);
    // The form's own slug field stays in the form (it is what the save reads); the line is the
    // way to edit it, so it is hidden unless it has an error to show.
    var slugField = fieldOf('slug');
    if (!slugField.querySelector('.text-error-emphasis')) {
      slugField.hidden = true;
    }
    title.parentNode.insertBefore(box, title.nextSibling);
    addViewButton(box, post, context);

    box.addEventListener('click', function (event) {
      if (event.target.closest && event.target.closest('.edit-slug')) {
        event.preventDefault();
        editPermalink(box, slug, post, context, live);
      }
    });
  }

  /** The View button of a published post (`#view-post-btn`), after the Edit button. */
  function addViewButton(box, post, context) {
    var link = box.querySelector('#sample-permalink a');
    if (post.status !== 'publish' || !link || box.querySelector('#view-post-btn')) {
      return;
    }
    var wrap = el('span', { id: 'view-post-btn' });
    wrap.appendChild(el('a', {
      href: link.getAttribute('href'),
      'class': 'button button-small',
      target: '_blank',
      rel: 'noopener'
    }, context.view_item || 'View'));
    box.insertBefore(wrap, box.querySelector('#editable-post-name-full') || null);
  }

  function editPermalink(box, realSlug, post, context, live) {
    var revertSlug = realSlug.value;
    var permalink = box.querySelector('#sample-permalink');
    var permalinkOrig = permalink.innerHTML;
    var anchor = permalink.querySelector('a');
    var buttons = box.querySelector('#edit-slug-buttons');
    var buttonsOrig = buttons.innerHTML;
    var holder = box.querySelector('#editable-post-name');
    var full = box.querySelector('#editable-post-name-full').textContent;
    var view = box.querySelector('#view-post-btn');
    if (!holder || !anchor) {
      return;
    }

    // The link's text without the link, so the slug can be a text box inside it.
    permalink.innerHTML = anchor.innerHTML;
    holder = box.querySelector('#editable-post-name');
    var revertHolder = holder.innerHTML;
    if (view) {
      view.hidden = true;
    }

    buttons.textContent = '';
    var save = el('button', { type: 'button', 'class': 'save button button-small' }, 'OK');
    var cancel = el('button', { type: 'button', 'class': 'cancel button-link' }, 'Cancel');
    buttons.appendChild(save);
    buttons.appendChild(document.createTextNode(' '));
    buttons.appendChild(cancel);

    // If more than a quarter of the slug is `%`, the box starts empty.
    var percents = full.split('%').length - 1;
    var start = percents > full.length / 4 ? '' : full;
    holder.textContent = '';
    holder.appendChild(el('label', { 'for': 'new-post-slug', 'class': 'screen-reader-text' },
      'URL Slug'));
    var input = el('input', {
      type: 'text', id: 'new-post-slug', autocomplete: 'off', spellcheck: 'false'
    });
    input.value = start;
    holder.appendChild(input);

    function restore() {
      if (view) {
        view.hidden = false;
      }
      buttons.innerHTML = buttonsOrig;
      permalink.innerHTML = permalinkOrig;
    }

    function focusEdit() {
      var edit = box.querySelector('.edit-slug');
      if (edit) {
        edit.focus();
      }
    }

    cancel.addEventListener('click', function () {
      holder.innerHTML = revertHolder;
      restore();
      if (realSlug.value !== revertSlug) {
        realSlug.value = revertSlug;
        changed(realSlug);
      }
      focusEdit();
    });

    save.addEventListener('click', function () {
      var wanted = input.value;
      if (wanted === full) {
        cancel.click();
        return;
      }
      var body = new URLSearchParams();
      body.set('post_id', post.id);
      body.set('new_slug', wanted);
      var title = inputOf('title');
      body.set('new_title', title ? title.value : '');
      body.set('_token', csrfToken());
      save.disabled = true;
      window.fetch(ADMIN + '/admin-ajax?action=sample-permalink', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'X-CSRF-TOKEN': csrfToken(), Accept: 'text/html' },
        body: body
      }).then(function (response) {
        if (!response.ok) {
          throw new Error('The permalink could not be saved (' + response.status + ').');
        }
        return response.text();
      }).then(function (html) {
        var next = document.createElement('div');
        next.innerHTML = html;
        // The server's slug (sanitised, and made unique) is the one the next save uses.
        var made = next.querySelector('#editable-post-name-full');
        var viewLink = view && box.querySelector('#view-post-btn');
        // The line is replaced as a whole, but the live region and the View button stay.
        Array.prototype.slice.call(box.children).forEach(function (child) {
          if (child !== live && child !== viewLink) {
            box.removeChild(child);
          }
        });
        while (next.firstChild) {
          box.insertBefore(next.firstChild, live);
        }
        if (viewLink) {
          viewLink.hidden = false;
          box.insertBefore(viewLink, box.querySelector('#editable-post-name-full') || live);
        }
        var slug = made ? made.textContent : wanted;
        if (realSlug.value !== slug) {
          realSlug.value = slug;
          changed(realSlug);
        }
        // As WordPress: OK only changes the line and the slug field; the post saves the slug.
        live.textContent = '';
        focusEdit();
      }).catch(function (error) {
        save.disabled = false;
        live.textContent = error.message;
      });
    });

    input.addEventListener('keydown', function (event) {
      // On Enter, only the slug is saved, not the post.
      if (event.key === 'Enter') {
        event.preventDefault();
        save.click();
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        cancel.click();
      }
    });
    input.addEventListener('keyup', function () {
      realSlug.value = input.value;
    });
    input.focus();
  }

  // -------------------------------------------------------------------------------------------

  function start() {
    var where = screen();
    if (!where || !fieldOf('status') || !fieldOf('slug')) {
      return;
    }
    var url = ADMIN + '/admin-ajax?action=mc-editor-context&post_type=' +
      encodeURIComponent(where.type) + (where.id ? '&post=' + encodeURIComponent(where.id) : '');
    window.fetch(url, { credentials: 'same-origin', headers: { Accept: 'application/json' } })
      .then(readJson).then(function (context) {
        if (where.isNew) {
          newScreen(context);
        }
        if (context.post) {
          previewButton(context.post);
          revisionsBox(context.post);
          permalinkLine(context);
        }
      }).catch(function () {
        // The form works without these extras.
      });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
}());
