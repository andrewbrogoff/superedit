//! Looking into a paused program. What the user types in the field of the panel "Debug" is worked out in the chosen function, and the
//! value of the name under the mouse, or at the caret, stands above its documentation.
//!
//! What is typed may change the program, because the user wants that. The mouse rests somewhere by chance, so it asks only for names, and
//! only where they mean what they mean to the program: in the function that is paused, in a text that is still the one it was started with.

use crate::backend::Asked;
use crate::debugger::DebugAsk;
use crate::document::explain;
use crate::editor::Editor;
use crate::find::{field, fill};
use crate::keys::{OpenSelected, SelectAbove, SelectBelow};
use crate::popup::Spot;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Task, Window};
use protocol::{DebugRequest, Failure, Request, Response, Variable};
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
            slow: Task::ready(()),
        }
    }
}

/// What the user types.
impl Workspace {
    pub(crate) fn work_out(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        let typed = &self.expressions.field;
        let expression = typed.read(cx).document.text();
        let Some(frame) = self.paused_frame().filter(|_| !self.expressions.is_waiting && !expression.trim().is_empty())
        else {
            return;
        };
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
        if number == self.paused.number {
            let result = result.map(one_variable).map_err(explain);
            self.show_answer(result, cx);
        }
    }

    pub(crate) fn earlier_expression(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_expression(self.expressions.place.checked_sub(1), cx);
    }

    pub(crate) fn later_expression(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_expression(Some(self.expressions.place + 1), cx);
    }

    fn go_to_expression(&mut self, place: Option<usize>, cx: &mut Context<Self>) {
        let Expressions { field, earlier, place: before, unfinished, .. } = &mut self.expressions;
        let Some(place) = place.filter(|place| *place <= earlier.len()) else { return };
        let typed = field.read(cx).document.text();
        if earlier.get(*before) != Some(&typed) {
            *unfinished = typed;
        }
        *before = place;
        let text = earlier.get(place).unwrap_or(unfinished).clone();
        let end = text.len();
        fill(field, text, end, cx);
    }
}

/// The value of a name.
impl Workspace {
    /// Asks for what the program has under the name at `at`, if it has one there.
    pub(crate) fn look_up(&mut self, spot: Spot, at: usize, by_mouse: bool, cx: &mut Context<Self>) {
        let names = self.editor().and_then(|editor| editor.read(cx).variable_at(at));
        let is_busy = self.expressions.is_waiting || self.expressions.waits_for_value;
        let (Some(names), Some(frame), false) = (names, self.paused_frame(), is_busy) else { return };
        self.expressions.waits_for_value = true;
        let asked = DebugAsk::Value { number: self.paused.number, spot, at, by_mouse };
        self.ask(Request::Debug(DebugRequest::Value { frame, names }), Asked::Debug(asked), cx);
    }

    /// If there is no value, the user hears nothing of it: not every name is a variable.
    pub(crate) fn value_was_told(
        &mut self,
        (number, spot, at, by_mouse): (u64, Spot, usize, bool),
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.expressions.waits_for_value = false;
        let is_wanted = if by_mouse { self.mouse_waits(at, window, cx) } else { self.is_waiting(spot, window, cx) };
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
        let here = here?;
        if function_around(here) != function_around(there?) {
            return None;
        }
        let around = here.parent()?;
        let is_first = around.child(0) == Some(here);
        match around.kind() {
            "attribute" | "member_expression" | "field_expression" if !is_first => self.names(around),
            "keyword_argument" if is_first => None, // In `f(size=1)`, that is a name of the other function.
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
