// This second reporter writes the results outside the project, apart from what tests print.
const { resolve, join } = require('node:path');
const fs = require('node:fs');
const { inspect } = require('node:util');

const longestName = 1000; // LONGEST_NODE_NAME in protocol, in UTF-16 units.
const separator = ' > ';

function textOf(value) {
    return typeof value === 'string' ? value : inspect(value);
}

function shorten(value, limit, keep = 0) {
    const text = textOf(value);
    // A long suite still leaves room for the child's own name at the end.
    const last = limit / 2;
    const first = Math.max(last, keep);
    return text.length <= first + last ? text : text.slice(0, first) + ' … ' + text.slice(-last);
}

function anotherRunner() {
    try {
        const file = resolve('package.json');
        const stat = fs.statSync(file);
        if (!stat.isFile() || stat.size > 1024 * 1024) return false;
        const { scripts, dependencies, devDependencies } = JSON.parse(fs.readFileSync(file, 'utf8'));
        return /\b(jest|vitest|mocha|ava)\b/.test(scripts?.test) ||
            ['jest', 'vitest', 'mocha', 'ava'].some(name => dependencies?.[name] || devDependencies?.[name]);
    } catch {
        return false;
    }
}

function explanation(error) {
    if (!error) return '';
    if (error.signal) return 'Stopped by ' + error.signal;
    if (error.exitCode != null) return 'Exit code ' + error.exitCode;
    return inspect(error.cause ?? error);
}

// start, pass and fail follow declaration order even when the tests ran concurrently.
module.exports = async function* report(source) {
    const flags = [process.env.NODE_OPTIONS, ...process.execArgv].join(' ').replaceAll('_', '-');
    const shared = /(?:^|\s)--(?:experimental-)?test-isolation[= ]none(?:\s|$)/.test(flags);
    const names = [];
    // The file of the outermost suite or test around the current one.
    let outermost;
    // The files that Node has started, by their real paths: it can start a link, but a test tells where it really is.
    const files = new Map();
    // Those that are not over. Node tells about one after the other, in this order.
    const running = new Set();
    let unknownCaller = false;
    const unfinished = new Map();
    const messages = new Map();
    let room = 1 << 20;
    let passed = 0, failed = 0, skipped = 0, todo = 0;
    let filePasses = 0, fileFailures = 0, suiteFailures = 0, cases = 0;
    let total;
    function ends(file) {
        if (!running.has(file)) return;
        // One that has ended itself early has no end of its own.
        for (const earlier of running) {
            running.delete(earlier);
            if (earlier === file) return;
        }
    }
    function resultOf({ type, data }) {
        if (type === 'test:summary') {
            if (data.file) {
                cases += data.counts.tests;
                ends(resolve(data.file));
            } else total = data;
            return;
        }
        // Older Nodes without isolation give only the name for an empty file.
        if (!data.file && !(shared && type === 'test:pass')) return;
        const group = resolve(data.file || data.name);
        if (type === 'test:stderr' || type === 'test:diagnostic') {
            // A syntax error or an exception after the last test is explained here alone.
            if (room > 0) {
                const part = textOf(data.message).slice(0, room);
                messages.set(group, shorten((messages.get(group) || '') + part, 20000));
                room -= part.length;
            }
            return;
        }
        if (!['test:dequeue', 'test:start', 'test:pass', 'test:fail'].includes(type)) return;
        // A failed root hook names the file but points at the hook instead of line one.
        const file = data.nesting === 0 && resolve(data.name) === group &&
            (!data.file || data.line === 1 && data.column === 1 || data.details?.error?.failureType === 'hookFailed');
        if (type === 'test:start') {
            if (!data.nesting) outermost = group;
            names.length = data.nesting;
            names.push(shorten(data.name, longestName));
            return;
        }
        // A cancellation can have no start, and a loop can start the same test more than once.
        if (!file) {
            const key = JSON.stringify([group, data.line, data.column, data.nesting, data.name]);
            const count = (unfinished.get(key) || 0) + (type === 'test:dequeue' ? 1 : -1);
            if (count > 0) unfinished.set(key, count);
            else unfinished.delete(key);
        }
        if (type === 'test:dequeue') {
            if (file) {
                files.set(fs.existsSync(group) ? fs.realpathSync(group) : group, group);
                running.add(group);
            }
            return;
        }
        if (file) ends(group);
        const { error, duration_ms } = data.details;
        const suite = data.details.type === 'suite';
        if (suite && (!error || error.failureType === 'subtestsFailed')) return;

        // An empty file gets a synthetic pass. A file can also fail after its last case.
        let outcome;
        let message = explanation(error);
        if (file && type === 'test:pass') {
            filePasses++;
            outcome = 'NoTests';
            message = 'No test was reported. The file may have none, or it ended early.';
        } else if (file) {
            fileFailures++;
            outcome = 'Unreadable';
            message = (messages.get(group) || '') + '\n' + message;
        } else if (suite && data.todo === undefined) {
            suiteFailures++;
            outcome = error.failureType === 'hookFailed' && error.message.startsWith('failed running after')
                ? 'CleanupFailed' : 'SetupFailed';
        } else if (data.skip !== undefined) {
            skipped++;
            outcome = 'Skipped';
            message = data.skip === true ? '' : data.skip;
        } else if (data.todo !== undefined) {
            // Node counts only cases in the summary, even when a suite itself fails as expected.
            if (suite) suiteFailures++;
            else todo++;
            outcome = error ? 'ExpectedFailure' : 'Skipped';
            const reason = data.todo === true ? 'TODO' : textOf(data.todo);
            if (!error) message = reason;
            else if (reason) message = reason + '\n' + message;
        } else if (type === 'test:fail') {
            failed++;
            outcome = 'Failed';
        } else {
            passed++;
            outcome = 'Passed';
        }
        // A helper can make a test or a suite. Whoever asks for the file or the suite must hear of them too.
        // Such a helper can be a file that Node starts too. A file that is over makes no tests any more.
        const [current] = running;
        // A later active file can also be this file's registration helper. Conversely an earlier
        // worker may have exited without a summary. Neither path alone is then a reliable rerun.
        const own = [group, data.nesting && outermost].map(path => files.get(path));
        const site = running.values().find(path => own.includes(path));
        if (!file && (!current || site && site !== current) && !unknownCaller) {
            fs.appendFileSync(results, '"UnknownCaller"\n');
            unknownCaller = true;
        }
        const caller = file ? group : site || current || data.nesting && outermost || group;
        // Keep every parent that can run alone. The window uses byte offsets into this same prefix.
        const parents = names.slice(0, data.nesting);
        const around = [];
        let keep = 0, bytes = 0;
        for (const parent of parents) {
            if (keep + parent.length > longestName) break;
            bytes += Buffer.byteLength(parent);
            around.push(bytes);
            bytes += separator.length;
            keep += parent.length + separator.length;
        }
        // Serde cannot read unpaired surrogates. Repair after joining so we notice a change in a suite name too.
        const joined = file ? '' : shorten([...parents, data.name].join(separator), longestName, keep);
        const name = joined.toWellFormed();
        return {
            group: caller,
            around,
            name,
            name_repaired: name !== joined,
            is_suite: suite,
            outcome,
            message: shorten(message, 20000).toWellFormed(),
            microseconds: Math.round(duration_ms * 1000),
            place: data.line > 0 ? [files.get(group) || group, data.line - 1] : null
        };
    }

    // Node would abort the run on a write error in a reporter destination. Write here instead
    // and keep draining events for the usual reporter even if our results file is full.
    const results = join(__dirname, 'results');
    let stopped = false;
    for await (const event of source) {
        if (stopped) continue;
        try {
            const result = resultOf(event);
            if (result) fs.appendFileSync(results, '{"Found":1}\n' + JSON.stringify({ Result: result }) + '\n');
        } catch {
            stopped = true;
        }
    }

    if (stopped || !total?.counts) return; // An incomplete report can never confirm a run.
    if (unfinished.size) return; // Node can count a whole file as passed despite an interrupted case.
    const counts = total.counts;
    const reported = passed + failed + skipped + todo;
    // With no workers there are no file summaries. Only the final summary can confirm these cases.
    if (shared) cases = reported;
    if (cases !== reported) return; // A worker reported more or fewer cases than we saw.
    if (counts.tests !== cases + filePasses + fileFailures) return; // Includes files, even interrupted ones.
    if (counts.passed !== passed + filePasses) return; // Empty files pass too.
    if (counts.failed + counts.cancelled !== failed + fileFailures) return; // Cancelled cases emit test:fail.
    if (counts.skipped !== skipped || counts.todo !== todo) return; // Both can look like passes.
    if (!total.success && !failed && !fileFailures && !suiteFailures) return; // An unexplained runner failure.
    try {
        if (!cases && anotherRunner()) console.log('superedit runs only Node’s own test runner.');
        fs.appendFileSync(results, '"End"\n');
    } catch {
        // No End tells the reader to keep the results but leave the run unchecked.
    }
};
