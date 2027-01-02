//! Looking into a paused program. What the user types in the field of the panel "Debug" is worked out in the chosen function, and the
//! value of the name under the mouse, or at the caret, stands above its documentation.
//!
//! What is typed may change the program, because the user wants that. The mouse rests somewhere by chance, so it asks only for names, and
//! only where they mean what they mean to the program: in the function that is paused, in a text that is still the one it was started with.

use crate::debugger::DebugAsk;
use crate::document::explain;
use crate::editor::Editor;
use crate::find::{field, fill};
use crate::keys::{OpenSelected, SelectAbove, SelectBelow};
use crate::popup::Spot;
use crate::workspace::Workspace;
use gpui::{App, Context, Entity, Task, Window};
use protocol::{DebugRequest, Failure, Response, Variable};
use std::iter::successors;
use std::time::Duration;
use text::Selection;
use tree_sitter::Node;

/// So long an expression may take before the panel says that it is still at work.
const SHORT: Duration = Duration::from_millis(500);

pub(crate) struct Expressions {
    pub field: Entity<Editor>,
    /// What was worked out before, each expression once, the last one at the end.
    earlier: Vec<String>,
    /// Which of them is in the field. Their number stands for a text that was not worked out yet.
    place: usize,
    /// That text, while one of the others is in the field.
    unfinished: String,
    /// Whether an answer is still to come. The debugger does one thing after the other, so more questions would only hold up the next step.
    pub is_waiting: bool,
    /// The same for the value of a name.
    pub waits_for_value: bool,
    /// Where the user has wanted a value last while one of the two was still to come, and whether by the mouse.
    next_name: Option<(Spot, usize, bool)>,
    /// Ends the time in which nobody needs to know that it takes time.
    slow: Task<()>,
}

impl Expressions {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let field = field("Work out an expression", "", cx);
        // Tab comes here between the functions and the variables.
        field.update(cx, |field, _| field.focus = field.focus.clone().tab_index(0));
        Self {
            field,
            earlier: Vec::new(),
            place: 0,
            unfinished: String::new(),
            is_waiting: false,
            waits_for_value: false,
            next_name: None,
            slow: Task::ready(()),
        }
    }
}

/// What the user types.
impl Workspace {
    pub(crate) fn work_out(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        let typed = &self.expressions.field;
        let expression = typed.read(cx).document.text();
        // What is shown may be from before the last step, and then the user means another function.
        let can_ask = !self.paused.shown.is_old && !expression.trim().is_empty();
        let Some(frame) = self.paused_frame().filter(|_| can_ask) else { return };
        if self.expressions.is_waiting {
            self.paused.said = Some(Ok("The last expression is still being worked out…"));
            return self.show_stop(cx);
        }
        // The next one is often typed from the start.
        let all = Selection { anchor: 0, head: expression.len() };
        typed.update(cx, |field, _| field.select(vec![all]));
        let expressions = &mut self.expressions;
        expressions.earlier.retain(|earlier| *earlier != expression);
        expressions.earlier.push(expression.clone());
        expressions.place = expressions.earlier.len() - 1;
        expressions.unfinished.clear();
        expressions.is_waiting = true;
        let number = self.paused.number;
        expressions.slow = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(SHORT).await;
            let _ = workspace.update(cx, |workspace, cx| {
                if workspace.paused.number == number {
                    workspace.paused.said = Some(Ok("Working it out…"));
                    workspace.show_stop(cx);
                }
            });
        });
        self.ask_debugger(DebugRequest::Evaluate { frame, expression }, DebugAsk::Expression { number }, cx);
    }

    pub(crate) fn was_worked_out(&mut self, number: u64, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        self.expressions.is_waiting = false;
        self.expressions.slow = Task::ready(());
        self.paused.said = None;
        if number == self.paused.number {
            let result = result.map(one_variable).map_err(explain);
            self.show_answer(result, cx);
        }
    }

    pub(crate) fn earlier_expression(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_expression(-1, cx);
    }

    pub(crate) fn later_expression(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_expression(1, cx);
    }

    fn go_to_expression(&mut self, step: isize, cx: &mut Context<Self>) {
        let Expressions { field, earlier, place, unfinished, .. } = &mut self.expressions;
        let typed = field.read(cx).document.text();
        if earlier.get(*place) != Some(&typed) {
            (*unfinished, *place) = (typed, earlier.len());
        }
        let Some(next) = place.checked_add_signed(step).filter(|next| *next <= earlier.len()) else { return };
        *place = next;
        let text = earlier.get(next).unwrap_or(unfinished).clone();
        let end = text.len();
        fill(field, text, end, cx);
    }
}

/// The value of a name.
impl Workspace {
    /// Asks for what the program has under the name at `at`, if it has one there, and if nothing else is to be worked out first.
    pub(crate) fn look_up(&mut self, spot: Spot, at: usize, by_mouse: bool, cx: &mut Context<Self>) {
        if self.expressions.is_waiting || self.expressions.waits_for_value {
            self.expressions.next_name = Some((spot, at, by_mouse));
            return;
        }
        let names = self.editor().and_then(|editor| editor.read(cx).variable_at(at));
        let (Some(names), Some(frame)) = (names, self.paused_frame()) else { return };
        self.expressions.waits_for_value = true;
        let asked = DebugAsk::Value { number: self.paused.number, spot, at, by_mouse };
        self.ask_debugger(DebugRequest::Value { frame, names }, asked, cx);
    }

    /// Must be called when an expression or a name was worked out. Asks for the name that had to wait, if the user is still there.
    pub(crate) fn look_up_next(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some((spot, at, by_mouse)) = self.expressions.next_name.take()
            && self.wants_value(spot, at, by_mouse, window, cx)
        {
            self.look_up(spot, at, by_mouse, cx);
        }
    }

    fn wants_value(&self, spot: Spot, at: usize, by_mouse: bool, window: &Window, cx: &App) -> bool {
        if by_mouse {
            self.spot(cx) == Some(spot) && self.mouse_waits(at, window, cx)
        } else {
            self.is_waiting(spot, window, cx)
        }
    }

    /// If there is no value, the user hears nothing of it: not every name is a variable.
    pub(crate) fn value_was_told(
        &mut self,
        (number, spot, at, by_mouse): (u64, Spot, usize, bool),
        result: Result<Response, Failure>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.expressions.waits_for_value = false;
        let is_wanted = self.wants_value(spot, at, by_mouse, window, cx);
        // If it is of an older stop, `close_old_popup` closes the window before it is drawn.
        if let Some(value) = result.ok().and_then(one_variable).filter(|_| is_wanted) {
            self.show_value(spot, at, by_mouse, (number, value), cx);
        }
    }
}

fn one_variable(answer: Response) -> Option<Variable> {
    if let Response::Variables(mut variables) = answer { variables.pop() } else { None }
}

impl Editor {
    /// The names that lead to the variable at a place, such as `self` and `items`. `None` if the place is in a comment or a string, in another
    /// function than the paused line, or behind a call or an index, which could do anything.
    fn variable_at(&self, at: usize) -> Option<Vec<String>> {
        let paused = self.paused_at.filter(|_| !self.has_changed_since_start())?;
        let known = self.highlighter.as_ref().filter(|known| known.is_read())?;
        let root = known.tree.as_ref()?.root_node();
        let [here, there] = [at, paused].map(|place| root.descendant_for_byte_range(place, place + 1));
        let (here, mut there) = (here?, there?);
        if matches!(there.kind(), "def" | "async") {
            there = there.parent()?.parent()?; // Python makes the function in that line, and is still outside of it.
        }
        if function_around(here) != function_around(there) {
            return None;
        }
        let around = here.parent()?;
        let before = successors(here.prev_sibling(), |node| node.prev_sibling()).find(|node| !node.is_extra());
        match around.kind() {
            // Not a comment or the dot, which are in there too.
            "attribute" | "member_expression" | "field_expression"
                if around.child(around.child_count() - 1) == Some(here) =>
            {
                self.names(around)
            }
            "keyword_argument" if before.is_none() => None, // In `f(size=1)`, that is a name of the other function.
            // The same in a macro of Rust, and the field in `vec![Shop { size: 1 }]`.
            "token_tree" if here.next_sibling().is_some_and(|sign| matches!(sign.kind(), ":" | "=")) => None,
            // `c` alone could be another variable than this one. In a macro of Rust, `a.c` is only a row of words and signs in the tree.
            // And in `import a.c` or `a::c`, it is no variable.
            _ if before.is_some_and(|sign| matches!(sign.kind(), "." | "::")) => None,
            _ => self.names(here),
        }
    }

    fn names(&self, node: Node) -> Option<Vec<String>> {
        let text = |node: Node| self.document.slice(node.byte_range());
        match node.kind() {
            "identifier" | "self" | "this" | "shorthand_property_identifier" | "shorthand_field_identifier" => {
                Some(vec![text(node)?])
            }
            "attribute" | "member_expression" | "field_expression" => {
                let mut names = self.names(node.child(0)?)?;
                let last = node.child(node.child_count().checked_sub(1)?)?;
                names.push(text(last)?);
                Some(names)
            }
            _ => None,
        }
    }
}

/// The innermost function around a piece of code. The same name can mean something else in another one.
fn function_around(node: Node) -> Option<usize> {
    let is_function = |node: &Node| {
        matches!(
            node.kind(),
            "function_definition"
                | "function_declaration"
                | "function_expression"
                | "generator_function"
                | "generator_function_declaration"
                | "arrow_function"
                | "method_definition"
                | "function_item"
                | "closure_expression"
                | "lambda"
                | "lambda_expression"
                | "test_declaration"
        )
    };
    successors(Some(node), |node| node.parent()).find(is_function).map(|function| function.id())
}
