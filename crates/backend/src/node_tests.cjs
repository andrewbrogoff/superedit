// Node loads this twice: as the starter to choose the options its version understands,
// then as the second reporter. Only this reporter's output goes to the private file.
const { resolve, join } = require('node:path');
const { pathToFileURL } = require('node:url');
const fs = require('node:fs');

if (require.main === module) {
    const args = process.argv.slice(2);
    const [major, minor] = process.versions.node.split('.').map(Number);
    // Earlier versions do not tell suites from tests in the results.
    const counts = major >= 24 || major === 23 && minor >= 9 || major === 22 && minor >= 15;
    if (counts) {
        args.push('--test-reporter=' + (major >= 23 ? 'spec' : 'tap'), '--test-reporter-destination=stdout',
                  '--test-reporter=' + pathToFileURL(__filename).href,
                  '--test-reporter-destination=' + join(__dirname, 'results'));
    }
    // A preload in NODE_OPTIONS must run only where it would with plain node --test.
    if (process.env.SUPEREDIT_NODE_OPTIONS) process.env.NODE_OPTIONS = process.env.SUPEREDIT_NODE_OPTIONS;
    delete process.env.SUPEREDIT_NODE_OPTIONS;
    const child = require('node:child_process').spawnSync(process.execPath, args, { stdio: 'inherit' });
    if (child.error) throw child.error;
    process.exitCode = child.status ?? 1;
}

function shorten(text, limit) {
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
    return error.cause?.stack || error.stack || error.message || String(error);
}

// start, pass and fail follow declaration order even when the tests ran concurrently.
module.exports = async function* report(source) {
    const names = [];
    const messages = new Map();
    let room = 1 << 20;
    let passed = 0, failed = 0, skipped = 0, todo = 0;
    let filePasses = 0, fileFailures = 0, cases = 0;
    let total;
    for await (const { type, data } of source) {
        if (type === 'test:summary') {
            if (data.file) cases += data.counts.tests;
            else total = data;
            continue;
        }
        if (!data.file) continue;
        const group = resolve(data.file);
        if (type === 'test:stderr' || type === 'test:diagnostic') {
            // A syntax error or an exception after the last test is explained here alone.
            if (room > 0) {
                const part = data.message.slice(0, room);
                messages.set(group, shorten((messages.get(group) || '') + part, 20000));
                room -= part.length;
            }
            continue;
        }
        if (type === 'test:start') {
            names.length = data.nesting;
            names.push(shorten(data.name, 1000));
            continue;
        }
        if (type !== 'test:pass' && type !== 'test:fail') continue;
        const { error, duration_ms } = data.details;
        const suite = data.details.type === 'suite';
        if (suite && (!error || error.failureType === 'subtestsFailed')) continue;

        // An empty file gets a synthetic pass. A file can also fail after its last case.
        const file = data.nesting === 0 && data.line === 1 && data.column === 1 && resolve(data.name) === group;
        let outcome;
        let message = explanation(error);
        if (file) {
            if (type === 'test:pass') {
                filePasses++;
                continue;
            }
            fileFailures++;
            outcome = 'Unreadable';
            message = (messages.get(group) || '') + '\n' + message;
        } else if (suite) {
            outcome = 'SetupFailed';
        } else if (data.skip) {
            skipped++;
            outcome = 'Skipped';
            message = data.skip === true ? '' : data.skip;
        } else if (data.todo) {
            todo++;
            outcome = 'ExpectedFailure';
            if (data.todo !== true) message = data.todo + '\n' + message;
        } else if (type === 'test:fail') {
            failed++;
            outcome = 'Failed';
        } else {
            passed++;
            outcome = 'Passed';
        }
        const result = {
            group,
            name: file ? '' : shorten(names.slice(0, data.nesting + 1).join(' > '), 1000),
            outcome,
            message: shorten(message, 20000),
            microseconds: Math.round(duration_ms * 1000),
            place: data.line > 0 ? [group, data.line - 1] : null
        };
        yield '{"Found":1}\n' + JSON.stringify({ Result: result }) + '\n';
    }

    // File summaries count real cases. The final summary includes Node's file stand-ins as well.
    if (!total) return;
    const counts = total.counts;
    if (cases !== passed + failed + skipped + todo || counts.tests !== cases + filePasses + fileFailures ||
        counts.passed !== passed + filePasses || counts.failed + counts.cancelled !== failed + fileFailures ||
        counts.skipped !== skipped || counts.todo !== todo || !total.success && !failed && !fileFailures) return;
    if (!cases && !fileFailures && anotherRunner()) console.log('superedit runs only Node’s own test runner.');
    yield '"End"\n';
};
