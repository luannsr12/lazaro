<!-- As regras estão em CONTRIBUTING.md. PR pequeno, de um assunto só, é revisado mais rápido. -->

## O que muda

<!-- O que a pessoa que usa ou mantém o Lázaro passa a ter. -->

## Por quê

<!-- O problema. Se houver uma issue: Fecha #123 -->

## Como foi testado

<!-- Testes novos, imagem de demonstração, unidade de teste. Diga também o que não foi testado. -->

## Conferência

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace --release` passam
- [ ] Mudança de comportamento tem teste
- [ ] A unidade de origem continua só leitura, e nada é gravado sem o usuário mandar
- [ ] Nenhuma dependência externa nova (ou ela foi combinada numa issue antes)
- [ ] Documentação e `CHANGELOG.md` atualizados, se algo mudou para quem usa
- [ ] Nenhum arquivo pessoal, imagem de disco ou nome real nos testes e capturas
