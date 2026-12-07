# Kligma con Claude Code

Kligma trae su propio servidor MCP: Claude Code (o Claude Desktop) puede leer los diseños, crear y
editar pantallas en la ventana abierta y convertir lo que selecciones en código de tu proyecto. Cada
persona usa su propia cuenta de Claude de Unergy, con las skills de la empresa que ya tiene
instaladas (por ejemplo `unergy-standards:frontend`), así que no hace falta una API key aparte.

## Activarlo (una vez)

1. Instala **Kligma** y **Klima Hub** en `/Applications`.
2. Abre Klima Hub → **Ajustes → Agentes de IA**.
3. Activa **"Permitir que los agentes de IA usen las apps Craft"** y, en **Instalación rápida**,
   agrega **Claude Code** (y Claude Desktop si lo usas). Klima Hub añade una sola entrada llamada
   **`Klima`** a la configuración de cada cliente; a través de ella Claude llega a todas las apps
   instaladas, Kligma incluida.
4. Reinicia Claude Code y comprueba que aparece:

   ```bash
   claude mcp list
   ```

   Debe listar `Klima` como conectado. Dentro de Claude Code, `/mcp` muestra sus herramientas.

Activa el interruptor **solo en Klima Hub**. Si también tienes ArtCraft Launcher, deja su
interruptor apagado: los dos escriben la misma lista de apps (`ArtCraft/mcp/apps.json`) y el último
en escribirla gana.

## Diseñar con Claude

Con Kligma abierta, pídele a Claude Code lo que quieres diseñar; trabaja en vivo en la ventana y lo
verás como un colaborador más ("Claude (agent)"). El servidor trae flujos listos que Claude puede
usar:

| Flujo | Para |
|---|---|
| `mobile_screen` | Una pantalla móvil a partir de una descripción |
| `landing_page` | Una landing para un producto |
| `design_system` | Variables, colores y estilos de un sistema de diseño |
| `prototype_flow` | Un prototipo navegable con varias pantallas |
| `design_review` | Revisar y terminar un diseño existente |
| `fix_comments` / `watch_comments` | Resolver los comentarios que el equipo deja en el archivo |

Ejemplo:

> Diseña en Kligma la pantalla de inicio de sesión de Vecinos para iPhone, con el sistema de diseño
> de Klima.

Lo que Claude abre o guarda queda en la carpeta de agentes, `~/Documents/ArtCraft/Agents/FigCraft`
(el nombre viene de la base de FigCraft).

## Del diseño al código

1. En Kligma, selecciona el frame que quieres implementar.
2. Abre Claude Code **en el repositorio del proyecto** (por ejemplo, el frontend en Nuxt).
3. Pídele:

   > Implementa el diseño seleccionado en Kligma en `pages/login.vue`.

Claude usa el flujo `implement_design`: lee el diseño con `design_context` (medidas, colores,
textos, componentes), exporta los assets reales, escribe el código y lo compara con el diseño
(`compare_design`). Como el repositorio es de Unergy, Claude aplica además las skills de la
empresa, como `unergy-standards:frontend` (Nuxt, TypeScript, Tailwind y shadcn), igual que en
cualquier otro desarrollo.

Con `component_mappings` y `sync_mappings` se asocian los componentes del diseño con los
componentes de código existentes, para que Claude los reutilice en lugar de crear unos nuevos.

## Problemas comunes

- **`claude mcp list` no muestra `Klima`**: revisa que el interruptor esté activo en Klima Hub y
  reinicia Claude Code.
- **Claude dice que no encuentra la ventana**: abre Kligma; si estaba cerrada, la primera llamada
  la abre y espera.
- **macOS bloquea Kligma al abrirla**: los builds actuales aún no están firmados por Apple. Clic
  derecho sobre Kligma → **Abrir**.
