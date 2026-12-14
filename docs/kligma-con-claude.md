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
4. Si Kligma estaba abierta, ciérrala y ábrela de nuevo: lee el permiso al arrancar.
5. Reinicia Claude Code y comprueba que aparece:

   ```bash
   claude mcp list
   ```

   Debe listar `Klima` como conectado. A través de `Klima`, Claude busca y usa las herramientas de
   cada app (`craft_find_tools`, `craft_call_tool`); si Kligma está cerrada, la primera llamada la
   abre y espera.

### Opcional: los flujos como comandos

La entrada `Klima` lleva las **herramientas** de Kligma, pero no sus **flujos** (`implement_design`,
`landing_page`…). Para tenerlos como comandos `/` en Claude Code, agrega Kligma también como entrada
propia (con el interruptor del hub activo, usa la ventana abierta):

```bash
A="$HOME/Documents/ArtCraft/Agents/FigCraft"
claude mcp add kligma -s user -- /Applications/Kligma.app/Contents/MacOS/figcraft-cli mcp \
  --automation-read-root "$A" --automation-write-root "$A"
```

Desde la 0.20, `figcraft-cli mcp` no arranca sin `--automation-read-root` y
`--automation-write-root`: las carpetas que el agente puede leer y escribir. Usa las carpetas de
agentes de Kligma (Preferencias › Agentes de IA; por defecto `Documentos/ArtCraft/Agents/FigCraft`)
o unas que las contengan; si no, la ventana rechaza al agente. Si ya lo habías agregado sin ellas,
`claude mcp remove kligma -s user` y vuelve a agregarlo.

En Claude Code aparecen como `/mcp__kligma__implement_design`, `/mcp__kligma__landing_page`, etc.

Activa el interruptor **solo en Klima Hub**. Si también tienes ArtCraft Launcher, deja su
interruptor apagado: los dos escriben la misma lista de apps (`ArtCraft/mcp/apps.json`) y el último
en escribirla gana.

## Desde claude.ai, sin instalar nada (conector)

Quien no tenga Kligma en su computador, o use Claude en la web o en el celular, puede conectar
Claude al servidor de Kligma. Sirve también para personas de fuera de Unergy que tengan cuenta en
Kligma.

1. En claude.ai: **Configuración → Conectores → Agregar conector personalizado**.
2. En **URL del servidor** pega `https://kligma.unergy.io/mcp` y dale **Continuar**.
3. Se abre la página **Conectar Kligma**: inicia sesión con tu usuario y la contraseña de Kligma (la
   misma de la app). Si es tu primera vez, usa **Elige tu contraseña**.
4. Listo: en un chat, pídele a Claude que trabaje en Kligma. Empieza listando tus archivos
   (`list_files`) y abriendo uno (`open_file`); los cambios se ven en vivo en la app de quien tenga el
   archivo abierto, con Claude como un colaborador más.

Claude solo puede hacer en cada archivo lo que tú puedes hacer (si solo puedes verlo, no puede
editarlo). Para quitarle el acceso, elimina el conector en claude.ai. En el servidor no hay ventana:
Claude revisa su trabajo con capturas (`screenshot`) y no puede abrir ni guardar archivos de tu
computador.

## Diseñar con Claude

Con Kligma abierta, pídele a Claude Code lo que quieres diseñar; trabaja en vivo en la ventana y lo
verás como un colaborador más ("Claude (agent)"). Si agregaste la entrada `kligma`, tienes además
estos flujos listos:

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

- **`kligma` sale como "Failed to connect"** (desde la 0.20): le faltan las carpetas de agentes;
  vuelve a agregarlo como arriba. La entrada `Klima` de Klima Hub tiene el mismo problema hasta que
  el hub pase esas carpetas al registrar Kligma.
- **`claude mcp list` no muestra `Klima`**: revisa que el interruptor esté activo en Klima Hub y
  reinicia Claude Code.
- **Claude dice que no encuentra la ventana**: abre Kligma; si estaba cerrada, la primera llamada
  la abre y espera.
- **macOS bloquea Kligma al abrirla**: los builds actuales aún no están firmados por Apple. Clic
  derecho sobre Kligma → **Abrir**.
