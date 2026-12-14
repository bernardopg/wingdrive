//! # Filename context
//! Each axis represents a topic shared by related English and Portuguese words.
//! Excluding the literal query from the context keeps every FTS hit from
//! receiving credit twice. Unknown topics fall back to lexical relevance.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::input::SearchMode;

const TOPICS: &[&str] = &[
	"invoice invoices receipt payment billing paid fatura faturas recibo pagamento cobrança boleto",
	"budget forecast revenue expenses finance financial orçamento orcamento despesas receita financeiro",
	"tax taxes income deduction imposto impostos renda declaração irpf",
	"contract agreement legal signature signed contrato assinatura assinado jurídico acordo",
	"trip travel vacation holiday flight hotel itinerary viagem férias ferias voo roteiro passagem",
	"photo photos picture image camera retrato foto fotos imagem fotografia câmera",
	"music audio song album track música musica faixa canção som",
	"video movie film cinema vídeo filme gravação",
	"meeting agenda minutes conference reunião reuniao ata conferência",
	"report analysis metrics summary relatório relatorio análise analise métricas resumo",
	"research paper study article references pesquisa estudo artigo referências",
	"school class course lesson student escola aula curso aluno",
	"health medical doctor exam hospital saúde medico médico exame",
	"recipe cooking food kitchen receita cozinha comida ingredientes",
	"backup restore snapshot recovery cópia copia restauração recuperação",
	"release version changelog update lançamento versão versao atualização",
	"test tests benchmark performance latency speed teste testes desempenho latência velocidade",
	"design sketch prototype layout mockup desenho protótipo esboço",
	"work job career resume employment trabalho emprego currículo carreira",
	"house home rent property casa aluguel imóvel moradia",
];

static TOPIC_BITS: LazyLock<HashMap<&'static str, u64>> = LazyLock::new(|| {
	let mut index = HashMap::new();
	for (i, topic) in TOPICS.iter().enumerate() {
		for word in topic.split_whitespace() {
			*index.entry(word).or_default() |= 1u64 << i;
		}
	}
	index
});

pub(super) struct Context {
	terms: Vec<String>,
	topics: u64,
}

pub(super) fn words(text: &str) -> impl Iterator<Item = &str> {
	text.split(|c: char| !c.is_alphanumeric())
		.filter(|s| !s.is_empty())
}

pub(super) fn topics(word: &str) -> u64 {
	TOPIC_BITS.get(word).copied().unwrap_or_default()
}

impl Context {
	pub fn new(query: &str) -> Option<Self> {
		let terms: Vec<_> = words(query).map(str::to_lowercase).collect();
		let topics = terms.iter().fold(0, |mask, word| mask | topics(word));
		(topics != 0).then_some(Self { terms, topics })
	}

	/// Cosine similarity of binary topic vectors.
	pub fn similarity(&self, name: &str) -> f32 {
		let context = words(&name.to_lowercase())
			.filter(|word| !self.terms.iter().any(|term| term == word))
			.fold(0, |mask, word| mask | topics(word));
		if context == 0 {
			return 0.0;
		}
		let norm = (self.topics.count_ones() * context.count_ones()) as f32;
		(self.topics & context).count_ones() as f32 / norm.sqrt()
	}
}

pub(super) fn metadata(mode: &SearchMode, size: i64, extension: Option<&str>) -> f32 {
	let mut score = match extension.map(str::to_ascii_lowercase).as_deref() {
		Some("pdf" | "doc" | "docx" | "txt" | "md") => 0.2,
		Some("jpg" | "png" | "gif" | "webp") => 0.1,
		_ => 0.0,
	};
	if (1025..10_000_000).contains(&size) {
		score += 0.1;
	}
	if matches!(mode, SearchMode::Full) && (1..100_000_000).contains(&size) {
		score += 0.05;
	}
	score
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn excludes_query_words_and_handles_mixed_topics() {
		assert!(TOPICS.len() <= u64::BITS as usize);
		assert!(Context::new("qzx42").is_none());
		let context = Context::new("Férias").unwrap();
		assert_eq!(context.similarity("férias_férias"), 0.0);
		assert_eq!(context.similarity("férias-hotel"), 1.0);
		assert_eq!(context.similarity("férias-budget"), 0.0);
		assert!(
			(context.similarity("férias-hotel-budget") - std::f32::consts::FRAC_1_SQRT_2).abs()
				< 1e-6
		);
	}
}
