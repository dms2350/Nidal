//! Los mensajes de Nidal en inglés (docs/fase69-plan.md). Se escriben y se guardan en español; quien
//! los enseña los traduce con el catálogo que comparte con la web, `messages.json`.

use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

/// Español → inglés, con los mismos huecos que en el código: `{name}`, `{}`, `{e:#}`…
const CATALOG: &str = include_str!("../../../web/src/lib/i18n/messages.json");

/// Trozos fijos y huecos, alternos: siempre hay un trozo más que huecos.
struct Template {
    fixed: Vec<String>,
    holes: Vec<String>,
}

impl Template {
    fn new(s: &str) -> Self {
        let (mut fixed, mut holes) = (vec![String::new()], vec![]);
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if matches!(c, '{' | '}') && chars.peek() == Some(&c) {
                chars.next();
                fixed.last_mut().unwrap().push(c);
            } else if c == '{' {
                holes.push(chars.by_ref().take_while(|c| *c != '}').collect());
                fixed.push(String::new());
            } else {
                fixed.last_mut().unwrap().push(c);
            }
        }
        Template { fixed, holes }
    }

    /// Lo que va en cada hueco, si `s` sale de esta plantilla.
    fn values<'a>(&self, s: &'a str) -> Option<Vec<&'a str>> {
        let (last, rest) = self.fixed[1..].split_last()?;
        let mut s = s.strip_prefix(&*self.fixed[0])?;
        let mut values = vec![];
        for f in rest {
            // Dos huecos seguidos: todo para el segundo.
            let (value, after) = s.split_once(f.as_str())?;
            values.push(value);
            s = after;
        }
        values.push(s.strip_suffix(last.as_str())?);
        Some(values)
    }

    fn fill(&self, holes: &[String], values: &[&str]) -> String {
        let mut by_name = HashMap::<&str, VecDeque<String>>::new();
        for (h, v) in holes.iter().zip(values) {
            by_name.entry(h).or_default().push_back(english(v));
        }
        let mut out = self.fixed[0].clone();
        for (h, f) in self.holes.iter().zip(&self.fixed[1..]) {
            out += &by_name
                .get_mut(h.as_str())
                .and_then(VecDeque::pop_front)
                .unwrap_or_default();
            out += f;
        }
        out
    }
}

/// De la que más texto fijo tiene a la que menos: «la imagen {} ya existe» va antes que «{} ya existe».
static TEMPLATES: LazyLock<Vec<(Template, Template)>> = LazyLock::new(|| {
    let all: HashMap<String, String> = serde_json::from_str(CATALOG).expect("messages.json");
    let mut all: Vec<_> = all
        .iter()
        .map(|(es, en)| (Template::new(es), Template::new(en)))
        .collect();
    let size = |t: &Template| t.fixed.iter().map(|f| f.chars().count()).sum::<usize>();
    all.sort_by_cached_key(|(es, _)| (std::cmp::Reverse(size(es)), es.fixed.concat()));
    all
});

fn known(s: &str) -> Option<String> {
    TEMPLATES.iter().find_map(|(es, en)| {
        if es.holes.is_empty() {
            return (es.fixed[0] == s).then(|| en.fixed[0].clone());
        }
        Some(en.fill(&es.holes, &es.values(s)?))
    })
}

/// `s` en inglés. Lo que no está en el catálogo (un nombre, lo que escribe otro programa o un mensaje de
/// un nodo de otra versión) se queda como viene.
pub fn english(s: &str) -> String {
    if let Some(en) = known(s) {
        return en;
    }
    // Un error con sus causas: «no se pudo arrancar la instancia: QEMU no respondió».
    for (i, _) in s.match_indices(": ") {
        let (head, tail) = (&s[..i], &s[i + 2..]);
        let (known_head, known_tail) = (known(head), english(tail));
        if known_head.is_some() || known_tail != tail {
            return format!("{}: {known_tail}", known_head.as_deref().unwrap_or(head));
        }
    }
    s.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los mismos casos que `messages.test.ts`.
    #[test]
    fn to_english() {
        let cases: Vec<[String; 2]> = serde_json::from_str(include_str!(
            "../../../web/src/lib/i18n/messages.cases.json"
        ))
        .unwrap();
        for [es, en] in cases {
            assert_eq!(english(&es), en);
        }
    }
}
