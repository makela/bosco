// The admin's script, in place of the IHP app's prod.js: only what the Rust
// admin's pages use of it. Forms and links work without it.

// Filters that apply when changed, without a button. The pages' policy runs
// no scripts written in their HTML, so not an onchange attribute.
document.addEventListener('DOMContentLoaded', function () {
    document.querySelectorAll('.js-submit-on-change').forEach(function (field) {
        field.addEventListener('change', function () { field.form.submit(); });
    });
});
document.addEventListener('DOMContentLoaded', function () {
    // A js-delete link asks first, unless it's js-delete-no-confirm, then
    // sends a POST with _method=DELETE to its address, which the site takes
    // as a DELETE, as IHP's links did.
    document.querySelectorAll('a.js-delete').forEach(function (link) {
        link.addEventListener('click', function (event) {
            event.preventDefault();
            var question = link.dataset.confirm || 'Are you sure you want to delete this?';
            if (!link.classList.contains('js-delete-no-confirm') && !window.confirm(question)) {
                return;
            }
            var form = document.createElement('form');
            form.method = 'POST';
            form.action = link.href;
            var method = document.createElement('input');
            method.type = 'hidden';
            method.name = '_method';
            method.value = 'DELETE';
            form.appendChild(method);
            document.body.appendChild(form);
            form.submit();
        });
    });

    // A time the server wrote in UTC, in the browser's own time zone and
    // date format, as IHP's dateTime did.
    document.querySelectorAll('time.date-time').forEach(function (time) {
        var date = new Date(time.dateTime);
        if (isNaN(date)) return;
        time.textContent = date.toLocaleDateString() + ', '
            + date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    });
});

// The packing list's "Mark as delivered" and "Undo": sent without leaving
// the page, so that the list stays where it is under one's thumb. The order
// is gone from it the next time it's opened.
document.addEventListener('DOMContentLoaded', function () {
    document.querySelectorAll('.js-packing-mark').forEach(function (part) {
        var forms = part.querySelectorAll('form');
        var status = part.querySelector('[role=status]');
        var row = part.closest('tr');

        function say(text, wrong) {
            status.textContent = text;
            status.classList.toggle('packing-wrong', wrong);
        }

        forms.forEach(function (form, undo) {
            var button = form.querySelector('input');
            var other = forms[1 - undo];
            form.addEventListener('submit', function (event) {
                event.preventDefault();
                if (button.disabled) return;
                button.disabled = true;
                // A redirect is to the login page: not followed, as it'd
                // look like it went well
                fetch(form.action, {
                    method: 'POST', headers: { 'X-In-Place': '1' }, redirect: 'manual'
                }).then(function (response) {
                    if (response.status === 204) return;
                    if (response.type === 'opaqueredirect') throw new Error('Log in again: reload the page.');
                    if (response.status !== 409) throw new Error('Something went wrong. Reload the page.');
                    return response.text().then(function (why) { throw new Error(why + '.'); });
                }, function () {
                    throw new Error('No connection. Try again.');
                }).then(function () {
                    var next = other.querySelector('input');
                    var focused = document.activeElement === button || document.activeElement === document.body;
                    form.hidden = true;
                    other.hidden = false;
                    say(undo ? '' : 'Delivered', false);
                    row.classList.toggle('packing-done', !undo);
                    // Not at once, or a double tap would take it back
                    next.disabled = true;
                    setTimeout(function () {
                        next.disabled = false;
                        button.disabled = false;
                        if (focused && document.activeElement === document.body) next.focus({ preventScroll: true });
                    }, 700);
                }, function (error) {
                    say(error.message, true);
                    button.disabled = false;
                });
            });
        });
    });
});

// The packing list's search: shows the customers with a name that begins
// with each of the words typed, accents or not. Hidden without this script.
document.addEventListener('DOMContentLoaded', function () {
    var part = document.querySelector('.js-packing-search');
    if (!part) return;
    var input = part.querySelector('input');
    var status = part.querySelector('[role=status]');

    // "Hämäläinen, Anna-Maija" as ["hamalainen", "anna", "maija"]
    function words(text) {
        return text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase()
            .split(/[^\p{L}\p{N}]+/u).filter(Boolean);
    }

    var sections = Array.from(document.querySelectorAll('.packing-list')).map(function (section) {
        return {
            element: section,
            rows: Array.from(section.querySelectorAll('tbody tr')).map(function (row) {
                var names = row.querySelectorAll('.packing-name > :not(.packing-unpaid)');
                return {
                    element: row,
                    names: words(Array.from(names).map(function (name) { return name.textContent; }).join(' '))
                };
            })
        };
    });

    function search() {
        var typed = words(input.value);
        var found = 0, all = 0;
        sections.forEach(function (section) {
            var here = 0;
            section.rows.forEach(function (row) {
                var fits = typed.every(function (word) {
                    return row.names.some(function (name) { return name.startsWith(word); });
                });
                row.element.classList.toggle('packing-other', !fits);
                if (fits) here++;
            });
            section.element.classList.toggle('packing-other', !here);
            found += here;
            all += section.rows.length;
        });
        status.textContent = !typed.length ? '' : found ? found + ' of ' + all + ' orders' : 'No order by that name';
    }

    input.addEventListener('input', function () {
        // Searching further down the list: what's found is at the top
        search();
        if (window.scrollY > 0 && part.getBoundingClientRect().top <= 0) {
            part.style.position = 'static';
            var top = part.getBoundingClientRect().top + window.scrollY;
            part.style.position = '';
            window.scrollTo(0, top);
        }
    });
    // The next name replaces the last one
    input.addEventListener('focus', function () { input.select(); });
    // Coming back to the page, the browser may fill in what was typed
    window.addEventListener('pageshow', search);
    part.hidden = false;
});

// A button that prints the page, hidden without this script
document.addEventListener('DOMContentLoaded', function () {
    document.querySelectorAll('.js-print').forEach(function (part) {
        part.querySelector('button').addEventListener('click', function () { window.print(); });
        part.hidden = false;
    });
});

// A welcome message's form: adding pictures to the text, and a preview. Both
// parts are hidden without this script.
document.addEventListener('DOMContentLoaded', function () {
    var tools = document.querySelector('.js-pictures');
    if (!tools) return;
    var text = tools.closest('form').querySelector('textarea');
    var button = tools.querySelector('button');
    var input = tools.querySelector('input[type=file]');
    var status = tools.querySelector('[role=status]');
    var preview = document.querySelector('.js-preview');
    var MAX_MB = 20;
    var DESCRIPTION = 'Description';

    // The server's answer as text, or an error that says what went wrong
    function post(address, body) {
        return fetch(address, { method: 'POST', body: body }).then(function (response) {
            return response.text().then(function (answer) {
                if (response.ok) return answer;
                var plain = (response.headers.get('Content-Type') || '').startsWith('text/plain');
                if (response.status === 413) answer = 'The picture is too big: at most ' + MAX_MB + ' MB.';
                else if (!plain || !answer) answer = 'Something went wrong. Try again.';
                throw new Error(answer);
            });
        }, function () {
            throw new Error('No connection to the site. Try again.');
        });
    }

    // Puts the picture after the line the cursor is on: beside a picture
    // that is there, or else as its own paragraph. Its description is
    // selected, to write over.
    function insert(address) {
        var value = text.value;
        var end = value.indexOf('\n', text.selectionEnd);
        if (end < 0) end = value.length;
        var before = value.slice(0, end);
        var after = value.slice(end);
        var line = before.slice(before.lastIndexOf('\n') + 1);
        var gap = '\n\n';
        if (!before.trim()) gap = '';
        else if (/^!\[.*\]\(.*\)\s*$/.test(line)) gap = '\n';
        else if (!line.trim()) gap = /\n\s*\n$/.test(before) ? '' : '\n';
        var rest = !after.trim() || /^\n\s*(\n|!\[)/.test(after) ? '' : '\n';
        text.setRangeText(gap + '![' + DESCRIPTION + '](' + address + ')' + rest, end, end);
        var start = end + gap.length + 2;
        text.focus();
        text.setSelectionRange(start, start + DESCRIPTION.length);
        show();
    }

    button.addEventListener('click', function () { input.click(); });
    input.addEventListener('change', function () {
        var files = Array.from(input.files);
        input.value = '';
        button.disabled = true;
        // One at a time, to keep their order
        files.reduce(function (before, file, i) {
            return before.then(function () {
                status.textContent = 'Adding picture ' + (i + 1) + '/' + files.length + '…';
                if (file.size > MAX_MB * 1024 * 1024) {
                    throw new Error('The picture is too big: at most ' + MAX_MB + ' MB.');
                }
                return post(tools.dataset.address, file).then(insert);
            });
        }, Promise.resolve()).then(function () {
            status.textContent = files.length
                ? 'Added. Write over "' + DESCRIPTION + '" what the picture shows, for those who can\'t see it.'
                : '';
        }, function (error) {
            status.textContent = error.message;
        }).then(function () { button.disabled = false; });
    });

    // The text as the front page shows it, a moment after the last change
    var latest = 0;
    function show() {
        var mine = ++latest;
        post(preview.dataset.address, new URLSearchParams({ text: text.value })).then(function (html) {
            if (mine === latest) preview.querySelector('div').innerHTML = html;
        }, function (error) {
            if (mine === latest) preview.querySelector('div').textContent = error.message;
        });
    }
    var waiting;
    text.addEventListener('input', function () {
        clearTimeout(waiting);
        waiting = setTimeout(show, 400);
    });
    tools.hidden = false;
    preview.hidden = false;
    show();
});
