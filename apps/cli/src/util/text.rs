//! Text that a service wrote, made safe to print.
//!
//! A terminal obeys control characters. An escape sequence in the title of an imported mail can
//! change the title of the window, move the cursor or hide the line above, and a direction mark
//! can show a text backwards. Each one is printed as `�`, so that the person sees that something
//! is there. JSON output does not come through here: it escapes what it must, and a program gets
//! the text as it is.

/// A text for one line: a line break in it would look like another row.
pub fn printable(text: &str) -> String {
	text.chars()
		.map(|c| match c {
			'\n' | '\t' => ' ',
			c if commands(c) => char::REPLACEMENT_CHARACTER,
			c => c,
		})
		.collect()
}

/// A text of many lines, which keeps its line breaks and tabs.
pub fn printable_lines(text: &str) -> String {
	text.replace("\r\n", "\n")
		.chars()
		.map(|c| match c {
			'\n' | '\t' => c,
			c if commands(c) => char::REPLACEMENT_CHARACTER,
			c => c,
		})
		.collect()
}

/// Whether a terminal may obey `c` instead of showing it: the control characters of ASCII and
/// Latin-1, and the marks that change the direction of a text.
fn commands(c: char) -> bool {
	c.is_control()
		|| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn what_a_terminal_obeys_is_shown_instead() {
		// Window title, clear screen, 8-bit CSI, backspace, carriage return, delete, reversed text.
		let title = "\u{1b}]0;owned\u{7}a\u{1b}[2J\u{9b}1Ab\u{8}\rc\u{7f}\u{202e}d\nnext\tcell";
		assert_eq!(printable(title), "�]0;owned�a�[2J�1Ab��c��d next cell");
		assert_eq!(
			printable_lines("one\r\ntwo\n\tthree\u{1b}[8m\rfour"),
			"one\ntwo\n\tthree�[8m�four"
		);
	}

	#[test]
	fn other_text_stays_as_it_is() {
		let text = "Ação: 日本語, 👩‍💻, e\u{301}, עברית";
		assert_eq!(printable(text), text);
		assert_eq!(printable_lines(text), text);
	}
}
