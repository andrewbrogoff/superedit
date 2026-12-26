// The starter chooses the options this Node understands. The workers mark a natural exit,
// and only the second reporter's output goes to the private results file.
const { resolve, join } = require('node:path');
const { pathToFileURL } = require('node:url');
const fs = require('node:fs');
const { inspect } = require('node:util');

// Node reports both an empty file and a process.exit(0) in mid-test as a file pass.
// Only the former reaches beforeExit. Registering a test hook here would change uncaught errors.
function marker(file) {
    return join(__dirname, require('node:crypto').hash('sha256', file));
}

if (process.env.NODE_TEST_CONTEXT === 'child-v8' && require('node:worker_threads').isMainThread) {
    const file = process.argv[1];
    process.once('beforeExit', () => {
        try {
            fs.writeFileSync(marker(file), '');
        } catch {
            // No mark means no confirmation, even on a full disk.
        }
    });
}

if (require.main === module) {
    const args = [...process.execArgv, ...process.argv.slice(2)];
    const [major, minor] = process.versions.node.split('.').map(Number);
    // These are the versions on which we checked the event fields and summary counts.
    const counts = major >= 24 || major === 23 && minor >= 9 || major === 22 && minor >= 15;
    if (counts) {
        args.push('--require=' + __filename,
                  '--test-reporter=' + (major >= 23 ? 'spec' : 'tap'), '--test-reporter-destination=stdout',
                  '--test-reporter=' + pathToFileURL(__filename).href, '--test-reporter-destination=stderr');
    }
    // A preload in NODE_OPTIONS must run only where it would with plain node --test.
    if (process.env.SUPEREDIT_NODE_OPTIONS) process.env.NODE_OPTIONS = process.env.SUPEREDIT_NODE_OPTIONS;
    delete process.env.SUPEREDIT_NODE_OPTIONS;
    const child = require('node:child_process').spawnSync(process.execPath, args, { stdio: 'inherit' });
    if (child.error) throw child.error;
    process.exitCode = child.status ?? 1;
}

function textOf(value) {
    return typeof value === 'string' ? value : inspect(value);
}

function shorten(value, limit) {
    const text = textOf(value);
    // JSON strings with an unpaired surrogate cannot be read by serde.
    const half = limit / 2;
    return (text.length <= limit ? text : text.slice(0, half) + ' … ' + text.slice(-half)).toWellFormed();
}

function anotherRunner() {
    try {
        const file = resolve('package.json');
        const stat = fs.statSync(file);
        if (!stat.isFile() || stat.size > 1024 * 1024) return false;
        const { scripts, dependencies, devDependencies } = JSON.parse(fs.readFileSync(file, 'utf8'));
        return (scripts?.test && !/\bnode\s+--test\b/.test(scripts.test)) ||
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
    const names = [];
    const messages = new Map();
    let room = 1 << 20;
    let passed = 0, failed = 0, skipped = 0, todo = 0;
    let filePasses = 0, fileFailures = 0, suiteFailures = 0, cases = 0;
    let total;
    function resultOf({ type, data }) {
        if (type === 'test:summary') {
            if (data.file) cases += data.counts.tests;
            else total = data;
            return;
        }
        if (!data.file) return;
        const group = resolve(data.file);
        if (type === 'test:stderr' || type === 'test:diagnostic') {
            // A syntax error or an exception after the last test is explained here alone.
            if (room > 0) {
                const part = textOf(data.message).slice(0, room);
                messages.set(group, shorten((messages.get(group) || '') + part, 20000));
                room -= part.length;
            }
            return;
        }
        if (type === 'test:start') {
            names.length = data.nesting;
            names.push(shorten(data.name, 1000));
            return;
        }
        if (type !== 'test:pass' && type !== 'test:fail') return;
        const { error, duration_ms } = data.details;
        const suite = data.details.type === 'suite';
        if (suite && (!error || error.failureType === 'subtestsFailed')) return;

        // An empty file gets a synthetic pass. A file can also fail after its last case.
        const file = data.nesting === 0 && resolve(data.name) === group;
        let outcome;
        let message = explanation(error);
        if (file) {
            if (type === 'test:pass') {
                if (fs.existsSync(marker(group))) filePasses++;
                return;
            }
            fileFailures++;
            outcome = 'Unreadable';
            message = (messages.get(group) || '') + '\n' + message;
        } else if (suite) {
            suiteFailures++;
            outcome = error.failureType === 'hookFailed' && error.message.startsWith('failed running after')
                ? 'CleanupFailed' : 'SetupFailed';
        } else if (data.skip) {
            skipped++;
            outcome = 'Skipped';
            message = data.skip === true ? '' : data.skip;
        } else if (data.todo) {
            todo++;
            outcome = error ? 'ExpectedFailure' : 'Skipped';
            const reason = data.todo === true ? 'TODO' : textOf(data.todo);
            message = error ? reason + '\n' + message : reason;
        } else if (type === 'test:fail') {
            failed++;
            outcome = 'Failed';
        } else {
            passed++;
            outcome = 'Passed';
        }
        return {
            group,
            name: file ? '' : shorten(names.slice(0, data.nesting + 1).join(' > '), 1000),
            outcome,
            message: shorten(message, 20000),
            microseconds: Math.round(duration_ms * 1000),
            place: data.line > 0 ? [group, data.line - 1] : null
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
    const counts = total.counts;
    if (cases !== passed + failed + skipped + todo) return; // Only file summaries count real cases.
    if (counts.tests !== cases + filePasses + fileFailures) return; // Includes files, even interrupted ones.
    if (counts.passed !== passed + filePasses || counts.failed + counts.cancelled !== failed + fileFailures ||
        counts.skipped !== skipped || counts.todo !== todo) return; // All outcomes must agree too.
    if (!total.success && !failed && !fileFailures && !suiteFailures) return; // An unexplained runner failure.
    try {
        if (!cases && !fileFailures && anotherRunner()) console.log('superedit runs only Node’s own test runner.');
        fs.appendFileSync(results, '"End"\n');
    } catch {
        // No End tells the reader to keep the results but leave the run unchecked.
    }
};
