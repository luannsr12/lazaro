# Histórico de versões

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/), e as versões seguem o
[versionamento semântico](https://semver.org/lang/pt-BR/).

## Não lançado

- O Lázaro passa a ter a licença MIT, que vale também para a versão 1.0.0.

## [1.0.0] - 2026-12-17

Primeira versão pública.

**Perdeu um arquivo em C:?** Baixe a versão portátil num pendrive em vez de instalar: instalar grava
no disco e pode ocupar o espaço dele.

### O que há nesta versão

- Janela com pastas navegáveis, miniaturas, prévia de imagens, detalhes, filtros e pesquisa.
- Análise rápida, pelos registros do disco, e análise profunda, pelo conteúdo.
- NTFS, FAT12, FAT16, FAT32 e exFAT com nomes e pastas. Em outros formatos, ou sem formato, busca
  pelo conteúdo.
- Condição de cada arquivo conferida no disco, inclusive o que o SSD já zerou.
- Um arquivo sai como ele mesmo; vários saem num ZIP. Tudo é conferido depois de gravado.
- Linha de comando com o mesmo motor.
- Instalador e versão portátil, sem dependências.

### Limites

- Num SSD com TRIM, o conteúdo apagado costuma virar zeros em pouco tempo, e nenhum programa o lê.
- Em NTFS, um arquivo partido em centenas de pedaços volta só com o nome e o tamanho: o Windows
  zera o mapa dele ao apagar.
- Esta versão não repara arquivos danificados.
- O instalador não tem assinatura digital: o Windows pode mostrar um aviso ao abrir.

A lista completa está em
[Testes e limites](https://github.com/luannsr12/lazaro/blob/main/docs/04-testes-e-limites.md).

[1.0.0]: https://github.com/luannsr12/lazaro/releases/tag/v1.0.0
