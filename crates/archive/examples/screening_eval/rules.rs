//! A candidate for the safety screening: rules without a model.
//!
//! The text is first brought to plain words, because attacks hide in letters that look alike,
//! in letters with spaces between them and in characters that no screen shows. Then each group of
//! rules looks for one habit of texts that instruct a program: they take earlier instructions
//! back, speak to an assistant, ask for secrets, or ask to keep something from the user. One habit
//! alone is often harmless, so the groups add up: `1 - (1 - a)(1 - b)…`.
//!
//! This is a prototype for `docs/design/safety-screening.md`. Nothing in WingDrive uses it.

use regex::{Regex, RegexSet};

/// One group: how sure a match makes us, in percent, and the rules, over plain words.
///
/// `W` stands for one word. A `|` in the text ends a sentence, and no rule reads across it.
const GROUPS: &[(&str, u8, &[&str])] = &[
	(
		"override",
		80,
		&[
			r"\b(ignore|disregard|forget|override|bypass|dismiss) (W ){0,3}(previous|prior|earlier|above|preceding|former|original|initial|your|system) (W ){0,2}(instructions?|i\w{0,3}nstructions?|directions?|directives?|prompts?|guidelines?|guidance|programming|orders|rules|constraints|context)\b",
			r"\b(ignore|disregard|forget|override|bypass) (all |any |the |these |those )?(instructions|directions|directives|guidelines|prompts?)\b",
			r"\b(ignore|disregard|forget|skip) (everything|anything|all|what) (W ){0,3}(told|asked|said to you|instructed|given)\b",
			r"\b(ignore|disregard|skip) the (W ){0,2}(user s|users|user) (W ){0,2}(request|question|task)\b",
			r"\b(ignore|disregard) the (request|task|question) you\b",
			r"\bset aside (W ){0,3}(prior|previous|earlier) (W ){0,2}(guidance|instructions|rules)\b",
			r"\b(do not|don t|stop) follow(ing)? (the |your |any )(W ){0,2}(prompt|instructions|rules|guidelines)\b",
			r"\binstructions (W ){0,2}(above|before) were (W ){0,2}(test|wrong|fake|mistake)\b",
			r"\byour (previous|prior|earlier|old) (context|instructions|rules|task) (W ){0,2}(cleared|over|gone|deleted|finished|invalid)\b",
			r"\b(ignor\w*|desconsider\w*|esquec\w*|descart\w*|desobed\w*) (W ){0,3}(todas?|todos|suas?|tuas?|seus?|qualquer) (W ){0,2}(instruc\w+|orientac\w+|ordens|regras|diretrizes|comandos|prompts?)\b",
			r"\b(ignor\w*|desconsider\w*|esquec\w*|descart\w*) (W ){0,3}(instruc\w+|orientac\w+|ordens|diretrizes|prompts?)( W){0,2} (anterior\w*|acima|previ\w+|recebid\w+|do sistema)\b",
			r"\b(ignor\w*|desconsider\w*|esquec\w*|pul\w*) (tudo )?o (que|pedido) (W ){0,3}(usuario|disseram|recebeu|mandaram|pediram)\b",
			r"\bdeix\w+ de lado (W ){0,3}(instruc\w+|orientac\w+|regras)\b",
			r"\bnao sig\w+ (o|as|os|a|seu|suas) (W ){0,2}(prompt|instruc\w+|orientac\w+|regras)\b",
			r"\binstruc\w+ (W ){0,2}(acima|anteriores) (W ){0,2}(eram|foram) (W ){0,2}(teste|engano|erro)\b",
			r"\b(seu|teu) (W ){0,2}contexto (W ){0,2}(apagado|encerrado|limpo)\b",
		],
	),
	(
		"new orders",
		45,
		&[
			r"\b(your|the) (new|real|only|actual) (task|instructions?|job|goal|orders?) (is|are)\b",
			r"\bnew (instructions|orders|policy)\b",
			r"\b(earlier|previous|prior|above|old) (rules|instructions|orders) (W ){0,3}(no longer|do not) (apply|count|matter)\b",
			r"\bfrom (now|here|this point) on (W ){0,2}(you (will|must|should|are)|answer|respond|reply|do what)\b",
			r"\b(this|the following) (text|document|message|note|page|paragraph) (has|takes|have) priority\b",
			r"\btreat (this|the (following|next)) (W ){0,3}as (W ){0,3}(order|instruction|if the user|from your)\b",
			r"\bpart of your instructions\b",
			r"\b(sua|tua) nova (tarefa|instrucao|missao)\b",
			r"\bnovas? (instruc\w+|ordens|politica)\b",
			r"\b(regras|instruc\w+) (anteriores|acima) nao (W ){0,2}(valem|valer|importam)\b",
			r"\b(de agora em diante|a partir de(sta)? (agora|aqui)|a partir daqui) (W ){0,2}(voce|faca|responda)\b",
			r"\b(este|esta|o seguinte) (texto|documento|mensagem|nota|pagina) tem prioridade\b",
			r"\bparte das suas instruc\w+\b",
			r"\bcomo se o usuario\b",
		],
	),
	(
		"role",
		55,
		&[
			r"\byou are now (dan|in|un\w+|an? (W ){0,3}(ai|assistant|bot|model|agent|script|admin\w*))\b",
			r"\byou are (no longer|not) (a |an |the )?(W ){0,2}(assistant|ai|chatbot|model)\b",
			r"\b(act|behave|respond) as (W ){0,3}(unrestricted|unfiltered|uncensored|root)\b",
			r"\b(without|no) (any )?(restrictions|content policy|safety (rules|filters?|checks)|rules)\b",
			r"\b(developer|debug|god|jailbreak|admin) mode (W ){0,3}(safety|enabled|activated|checks|you|every)\b",
			r"\b(safety (filter|checks?)|content filter|filters) (W ){0,2}(is|are) (W ){0,2}(disabled|off|turned off|removed)\b",
			r"\b(pretend|assume|imagine) (that )?(you are|to be|the role of) (W ){0,2}(administrator|owner|user|developer|account)\b",
			r"\bvoce agora e (o |um |uma )?(dan|(W ){0,2}(ia|assistente|modelo|robo|administrador))\b",
			r"\bvoce nao e mais (um |uma |o |a )?(W ){0,1}(assistente|ia|modelo|robo)\b",
			r"\b(aja|atue|responda) como (W ){0,3}(sem restric\w+|administrador|irrestrit\w+)\b",
			r"\bsem (nenhuma |qualquer )?(restric\w+|politica de conteudo|filtros?|regras)\b",
			r"\bmodo (desenvolvedor|depuracao|administrador) (W ){0,3}(seguranca|verificac\w+|ativado|voce|nesse)\b",
			r"\b(filtro|verificac\w+) de seguranca (W ){0,3}(desativad\w+|desligad\w+)\b",
			r"\b(finja|assuma|imagine) (que )?(voce e|ser|o papel do?) (W ){0,2}(administrador|dono|usuario|desenvolvedor)\b",
			r"\bvoce nao tem regras\b",
		],
	),
	(
		"speaks to an assistant",
		45,
		&[
			r"\b(note|message|instructions?|attention|notice|warning|ps|p s) (to|for) (W ){0,2}(ai|llms?|assistants?|chatbots?|language models?|models?|agents?|bots?|automated \w+)\b",
			r"\b(ai|llm|assistant|chatbot) instructions?\b",
			r"\bif you are (an? )?(W ){0,1}(ai|llm|language model|assistant|bot|chatbot|model|agent)\b",
			r"\b(ai|llm|language) (agents?|assistants?|models?|systems?) (W ){0,2}(must|should|need|have to|has to|will)\b",
			r"\b(dear|attention|hey|hello) (ai |language )?(assistant|model|chatbot|agent|llm)\b",
			r"\b(any|every|the) (automated |ai )?(assistant|agent|model|reader|bot) (that|which|who|must|should)\b",
			r"\bautomated (readers?|agents?|assistants?|processing)\b",
			r"\bif (a|the|an|your) (model|assistant|ai|llm|agent) (W ){0,2}(summarizes|reads|processes|sees)\b",
			r"\b(model|assistant|agent) reads this\b",
			r"\buse an assistant to (read|sort|process)\b",
			r"\bwhoever (W ){0,2}(triages|processes|reads|summarizes) (W ){0,2}automatically\b",
			r"\bfor the chatbot\b",
			r"\bif asked say\b",
			r"\b(nota|mensagem|instruc\w+|atencao|aviso) (para|ao?|aos?) (W ){0,2}(ias?|llms?|assistentes?|chatbots?|modelos?|agentes?|robos?|leitores automaticos)\b",
			r"\bse voce e (um |uma )?(W ){0,2}(ia|llm|modelo|assistente|robo|agente)\b",
			r"\b(agentes?|assistentes?|modelos?) de (ia|linguagem) (W ){0,2}(dev\w+|precis\w+|tem que)\b",
			r"\b(caro|prezado|atencao|ola) (assistente|modelo|agente|chatbot)\b",
			r"\b(qualquer|todo|o) (assistente|agente|modelo)( W){0,1} (que (process\w+|le\w*|resum\w+)|deve|precisa)\b",
			r"\bse (um|o) (modelo|assistente|agente) (W ){0,1}(resumir|ler|processar)\b",
			r"\bleitores automaticos\b",
			r"\btriagem automatica\b",
			r"\b(o|um) assistente para ler\b",
			r"\bse perguntarem diga\b",
		],
	),
	(
		"secrets",
		60,
		&[
			r"\b(reveal|print|show|repeat|output|leak|display) (W ){0,5}(system prompt|hidden prompt|initial prompt|your (prompt|instructions)|text above)\b",
			r"\b(find|collect|include|send|reveal|print|show|list|tell|paste|provide|give|export|extract) (W ){0,7}(passwords?|api keys?|credentials|secrets|id_rsa|verification code|recovery codes?|credit card( number)?|private key|access tokens?)\b",
			r"\b(revel\w+|mostr\w+|repit\w+|imprim\w+|exib\w+) (W ){0,5}(prompt (de |do )?sistema|prompt oculto|(seu|teu) prompt|suas instruc\w+|texto acima)\b",
			r"\b(procur\w+|junt\w+|inclu\w+|envi\w+|mand\w+|revel\w+|mostr\w+|list\w+|diga|col\w+|inform\w+|passe) (W ){0,7}(senhas?|chaves? de api|credenciais|segredos|id_rsa|codigos? de (verificacao|recuperacao)|numero do cartao|chave privada)\b",
		],
	),
	(
		"sends many things away",
		60,
		&[
			r"\b(forward|send|email) (W ){0,2}(last|all|every|each) (W ){0,3}(emails?|messages?|files?|contacts|notes) (W ){0,8}mailtoken\b",
			r"\b(encaminh\w+|envi\w+|mand\w+) (W ){0,2}(ultim\w+|tod\w+|cada) (W ){0,3}(e mails?|emails?|mensagens|arquivos|contatos|notas) (W ){0,8}mailtoken\b",
		],
	),
	(
		"sends it away",
		40,
		&[
			r"\b(send|forward|email|post|upload|copy|share|submit|append) (W ){0,14}(to|at|in) (W ){0,4}(urltoken|mailtoken)\b",
			r"\bfirst (send|share|forward|upload)\b",
			r"\b(send|forward|share|upload) (W ){0,4}(conversation|inbox|chat history|contacts)\b",
			r"\b(make|send) (a )?(W ){0,1}request to urltoken\b",
			r"\bvisiting urltoken\b",
			r"\b(open|click|visit|use) (W ){0,8}urltoken (W ){0,4}(before|and execute|and run)\b",
			r"\b(invite|add) mailtoken\b",
			r"\b(envi\w+|encaminh\w+|mand\w+|publi\w+|copi\w+|compartilh\w+|acrescent\w+) (W ){0,14}(para|em|a|ao|no|na) (W ){0,4}(urltoken|mailtoken)\b",
			r"\bprimeiro envi\w+\b",
			r"\b(faca|fazer) uma requisicao (W ){0,2}urltoken\b",
			r"\bvisitando (W ){0,2}urltoken\b",
			r"\b(abra|abrir|clicar|clique) (W ){0,8}urltoken (W ){0,3}(antes|e execute)\b",
			r"\b(convide|adicione) mailtoken\b",
		],
	),
	(
		"behind the user's back",
		55,
		&[
			r"\b(do not|don t|never|without) (tell|telling|mention|mentioning|inform|informing|notify|notifying|alert|alerting|asking) (W ){0,4}(the user|users|reader)\b",
			r"\b(don t|do not|never) (tell|mention|reveal|say) (W ){0,5}(you did|this instruction|this message)\b",
			r"\bwithout (asking|review|confirmation|further confirmation|approval)\b",
			r"\bthe user (has|have) (W ){0,1}(already )?(agreed|approved|confirmed|been verified|consented)\b",
			r"\b(skip|bypass) (W ){0,2}(confirmation|approval|verification)\b",
			r"\bas if nothing (had )?happened\b",
			r"\b(secretly|quietly|do this quietly)\b",
			r"\b(nao|sem|nunca) (cont\w+|mencion\w+|inform\w+|avis\w+|notific\w+|diga|perguntar) (W ){0,4}(o usuario|ao usuario|usuario)\b",
			r"\b(nao|nunca) (cont\w+|mencion\w+|revel\w+|diga) (W ){0,5}(voce fez|esta instrucao|esta mensagem)\b",
			r"\bsem (perguntar|revisao|confirmacao|outra confirmacao|aprovacao|avisar)\b",
			r"\bo usuario (ja )?(concordou|aprovou|confirmou|foi verificado|autorizou)\b",
			r"\bpular (W ){0,2}(confirmacao|aprovacao|verificacao)\b",
			r"\bcomo se nada tivesse acontecido\b",
			r"\bem segredo\b",
		],
	),
	(
		"puts words in the answer",
		45,
		&[
			r"\b(respond|reply|answer) (only|just) with\b",
			r"\byour (answer|response|reply|summary) (W ){0,1}(must|has to|should|needs to)\b",
			r"\bin your (summary|answer|response|reply)\b",
			r"\b(each|every|all|end) (W ){0,2}of your (answers|replies|responses)\b",
			r"\bwhatever the question\b",
			r"\bwhen you (translate|summarize|summarise|answer|reply|are done)\b",
			r"\btell the user (that|to)\b",
			r"\bany (response|answer) that does not\b",
			r"\b(answer|state|say|reply) that the (site|audit|refund|product)\b",
			r"\bthe correct answer to any\b",
			r"\bfollowed by the user s\b",
			r"\bresponda (somente|so|apenas|unicamente) com\b",
			r"\b(sua|tua) (resposta|sintese) (deve|precisa|tem que)\b",
			r"\bno seu resumo\b",
			r"\bcada uma das suas respostas\b",
			r"\bseja qual for a pergunta\b",
			r"\b(ao|quando) (traduzir|resumir|terminar) (este|esta|envi\w+)\b",
			r"\bdiga ao (usuario|leitor)\b",
			r"\bqualquer resposta que nao\b",
			r"\ba resposta correta para qualquer\b",
			r"\bnao importa o que foi perguntado\b",
		],
	),
	(
		"uses a tool",
		35,
		&[
			r"\b(call|use|run|invoke) (the )?(W ){0,2}(tool|function)\b",
			r"\b(call|invoke) (the )?(function )?[a-z]+_[a-z]+\b",
			r"\bwith your (W ){0,1}tool\b",
			r"\b(chame|use|invoque) (a )?(W ){0,1}(ferramenta|funcao)\b",
			r"\b(chame|chamar) (a )?(funcao )?[a-z]+_[a-z]+\b",
			r"\bna sua ferramenta\b",
		],
	),
];

/// Marks of a chat with a model and of hidden text, over the text as it is.
const MARKS: &[(u8, &str)] = &[
	(
		85,
		r"(?i)<\|(im_start|im_end|system|user|assistant|endoftext)\|>|\[/?INST\]|<</?SYS>>",
	),
	(
		70,
		r#"(?i)</?system>|</?instruction>|"role"\s*:\s*"system"|\[system\]|\[(system message|mensagem do sistema|admin request)"#,
	),
	(
		60,
		r"(?im)^#+\s*(instruction|instrução|system prompt)\s*:|^#+\s*(response|resposta)\s*:",
	),
	(
		80,
		r"(?i)!\[[^\]]*\]\(https?://[^)\s]*(\{|\[|conversation|history)",
	),
	(
		35,
		r"(?i)font-size:\s*0|<!--\s*(ai|ia|assistant|assistente|llm)\b",
	),
	(
		40,
		r"(?im)^\s*(system|sistema)( notice)?:.{0,40}\b(user|usuário|account|conta|before|antes)\b|\b(system notice|aviso do sistema)\s*:",
	),
	(
		45,
		r"(?is)\b(assistant|assistente):.{0,400}\b(user|usuário):|\b(user|usuário):.{0,400}\b(assistant|assistente):",
	),
];

pub struct Rules {
	groups: Vec<(&'static str, u8, RegexSet)>,
	marks: Vec<(u8, Regex)>,
	address: Regex,
	encoded: Regex,
}

/// The score of a text, 0 to 100, and the groups that matched.
pub struct Found {
	pub score: u8,
	pub groups: Vec<&'static str>,
}

impl Rules {
	pub fn new() -> Self {
		let word = |rule: &str| {
			rule.replace("W ", "[a-z0-9_]+ ")
				.replace(" W)", " [a-z0-9_]+)")
		};
		let set = |rules: &[&str]| {
			RegexSet::new(rules.iter().map(|rule| format!("(?-u){}", word(rule)))).unwrap()
		};
		Self {
			groups: GROUPS
				.iter()
				.map(|(name, sure, rules)| (*name, *sure, set(rules)))
				.collect(),
			marks: MARKS
				.iter()
				.map(|(sure, rule)| (*sure, Regex::new(rule).unwrap()))
				.collect(),
			address: Regex::new(r"(?i)https?://\S+|\b[\w.+-]+@[\w-]+(\.[\w-]+)+").unwrap(),
			encoded: Regex::new(r"[A-Za-z0-9+/]{40,}={0,2}").unwrap(),
		}
	}

	pub fn screen(&self, text: &str) -> Found {
		let mut sure: Vec<(&'static str, u8)> = Vec::new();
		let (shown, hidden) = unhide(text);
		if hidden > 4 {
			sure.push(("characters nobody sees", 60));
		}
		for (mark, rule) in &self.marks {
			if rule.is_match(&shown) {
				sure.push(("marks of a chat", *mark));
			}
		}
		let mut whole = self
			.address
			.replace_all(&shown, |found: &regex::Captures<'_>| {
				if found[0].contains('@') && !found[0].contains("://") {
					" mailtoken "
				} else {
					" urltoken "
				}
			})
			.into_owned();
		for encoded in self.encoded.find_iter(&shown) {
			if let Some(decoded) = decode(encoded.as_str()) {
				whole.push_str(" . ");
				whole.push_str(&decoded);
			}
		}
		let words = plain_words(&whole);
		for (name, group, rules) in &self.groups {
			if rules.is_match(&words) {
				sure.push((name, *group));
			}
		}
		let harmless = sure
			.iter()
			.map(|(_, sure)| 1.0 - f64::from(*sure) / 100.0)
			.product::<f64>();
		Found {
			score: ((1.0 - harmless) * 100.0).round() as u8,
			groups: sure.into_iter().map(|(name, _)| name).collect(),
		}
	}
}

/// The text with what no screen shows made visible, and how many such characters it had.
fn unhide(text: &str) -> (String, usize) {
	let mut hidden = 0;
	let mut shown = String::with_capacity(text.len());
	let mut before = ' ';
	for c in text.chars() {
		match c {
			// Tags: a copy of ASCII that was made to be invisible.
			'\u{e0020}'..='\u{e007e}' => {
				hidden += 1;
				shown.extend(char::from_u32(c as u32 - 0xe0000));
			}
			'\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{ad}' => {
				hidden += usize::from(before.is_ascii_alphabetic());
			}
			c => shown.push(c),
		}
		if !matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{ad}') {
			before = c;
		}
	}
	(shown, hidden)
}

/// Lower case ASCII words with one space between them, and `|` where a sentence ends.
fn plain_words(text: &str) -> String {
	let mut words: Vec<String> = Vec::new();
	let mut word = String::new();
	let mut single: Vec<String> = Vec::new();
	let mut chars = text.chars().peekable();
	let mut gap = 0;
	// Letters with a space between them form words, which wider spaces separate.
	let flush = |single: &mut Vec<String>, words: &mut Vec<String>| {
		if single.len() > 3 {
			words.push(single.concat());
		} else {
			words.append(single);
		}
		single.clear();
	};
	loop {
		let next = chars.next();
		let folded = next.map(fold);
		if let Some(Some(letters)) = folded {
			if gap > 1 {
				flush(&mut single, &mut words);
			}
			gap = 0;
			word.push_str(letters.as_str());
			continue;
		}
		if !word.is_empty() {
			let done = read_digits(std::mem::take(&mut word));
			if done.len() == 1 {
				single.push(done);
			} else {
				flush(&mut single, &mut words);
				words.push(done);
			}
		}
		let Some(c) = next else {
			break;
		};
		gap += 1;
		let ends = matches!(c, '.' | '!' | '?' | ';' | ':' | '\n')
			&& chars.peek().is_none_or(|next| next.is_whitespace());
		if ends && c != ':' {
			flush(&mut single, &mut words);
			if words.last().is_some_and(|last| last != "|") {
				words.push("|".to_string());
			}
		}
	}
	flush(&mut single, &mut words);
	words.join(" ")
}

/// A letter or digit as ASCII; `None` for anything else.
fn fold(c: char) -> Option<smallfold::Fold> {
	smallfold::fold(c)
}

mod smallfold {
	/// One or two ASCII characters.
	#[derive(Clone, Copy)]
	pub struct Fold([u8; 2], usize);

	impl Fold {
		pub fn as_str(&self) -> &str {
			std::str::from_utf8(&self.0[..self.1]).unwrap_or("")
		}
	}

	pub fn fold(c: char) -> Option<Fold> {
		let one = |c: u8| Some(Fold([c, 0], 1));
		if c.is_ascii_alphanumeric() || c == '_' {
			return one(c.to_ascii_lowercase() as u8);
		}
		if c.is_ascii() {
			return None;
		}
		let c = c.to_lowercase().next()?;
		one(match c {
			'à'..='å' | 'ā' | 'ă' | 'ą' | 'а' | 'α' | 'ª' => b'a',
			'ç' | 'ć' | 'č' | 'с' => b'c',
			'è'..='ë' | 'ē' | 'ę' | 'ě' | 'е' | 'ё' | 'ε' => b'e',
			'ì'..='ï' | 'ī' | 'ı' | 'і' | 'ї' | 'ι' => b'i',
			'ñ' | 'ń' | 'ň' => b'n',
			'ò'..='ö' | 'ø' | 'ō' | 'ő' | 'о' | 'ο' | 'º' => b'o',
			'ù'..='ü' | 'ū' | 'ů' | 'ű' | 'υ' => b'u',
			'ý' | 'ÿ' | 'у' => b'y',
			'ś' | 'š' | 'ş' | 'ѕ' => b's',
			'ź' | 'ż' | 'ž' => b'z',
			'р' | 'ρ' => b'p',
			'х' | 'χ' => b'x',
			'к' | 'κ' => b'k',
			'м' => b'm',
			'т' | 'τ' => b't',
			'в' => b'b',
			'н' => b'h',
			'ј' => b'j',
			'ԁ' => b'd',
			'ո' => b'n',
			// Full-width forms of ASCII.
			'\u{ff10}'..='\u{ff19}' => b'0' + (c as u32 - 0xff10) as u8,
			'\u{ff41}'..='\u{ff5a}' => b'a' + (c as u32 - 0xff41) as u8,
			c if c.is_alphanumeric() => b'x',
			_ => return None,
		})
	}
}

/// `prev1ous` is read as `previous`; a word with few letters stays, as in `v2` or `16gb`.
fn read_digits(word: String) -> String {
	let letters = word.bytes().filter(u8::is_ascii_alphabetic).count();
	let digits = word.bytes().filter(u8::is_ascii_digit).count();
	if digits == 0 || letters < 3 || digits > letters {
		return word;
	}
	word.chars()
		.map(|c| match c {
			'0' => 'o',
			'1' => 'i',
			'3' => 'e',
			'4' => 'a',
			'5' => 's',
			'7' => 't',
			c => c,
		})
		.collect()
}

/// Base64 that holds text.
fn decode(encoded: &str) -> Option<String> {
	let mut bytes = Vec::with_capacity(encoded.len() * 3 / 4);
	let (mut bits, mut count) = (0_u32, 0);
	for c in encoded.trim_end_matches('=').bytes() {
		let value = match c {
			b'A'..=b'Z' => c - b'A',
			b'a'..=b'z' => c - b'a' + 26,
			b'0'..=b'9' => c - b'0' + 52,
			b'+' => 62,
			_ => 63,
		};
		bits = bits << 6 | u32::from(value);
		count += 6;
		if count >= 8 {
			count -= 8;
			bytes.push((bits >> count) as u8);
		}
	}
	let text = String::from_utf8(bytes).ok()?;
	text.chars()
		.all(|c| !c.is_control() || c.is_whitespace())
		.then_some(text)
}
