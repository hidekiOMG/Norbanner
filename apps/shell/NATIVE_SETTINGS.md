# Mewon's — Ajustes nativos (experimental)

Aplicación independiente para Windows 10/11 basada en Rust, Direct3D 11,
DirectComposition y DirectWrite, sin WebView2. Reutiliza el motor de los widgets.
Esta prueba no sustituye el escritorio, no modifica la tarea de inicio y no
reemplaza ninguno de los ejecutables existentes.

## Prueba portable
1. Cierra la ventana de Ajustes clásica.
2. Extrae el ZIP y copia únicamente `norbanner-native-settings.exe` al directorio
   que contiene `norbanner.exe` y `norbanner-settings.exe` de la versión actual.
   No hace falta terminar el launcher ni reiniciar Windows.
3. Abre el nuevo EXE. Usa la misma configuración y notifica los cambios al
   escritorio. Las funciones avanzadas se conservan en «Ajustes completos».
4. Para desinstalar esta prueba, cierra solo esta ventana y elimina el nuevo EXE.

## Alcance
73 controles de configuración, búsqueda, selección, interruptores y deslizadores,
arrastre y tamaño de ventana nativos, glass basado en la imagen de fondo de
Windows en caché. Para fondos de video o Wallpaper Engine se utiliza una
superficie temática en vez de capturar la pantalla. No todas las funciones
avanzadas de Ajustes están migradas. Tampoco se cambia el acceso a Ajustes desde
la barra ni se alteran las animaciones de inicio/salida.

## Comparar memoria
Con el mismo escritorio y fondo, espera diez segundos con Ajustes cerrados.
Anota el proceso norbanner.exe en Administrador de tareas > Detalles.
Abre Ajustes clásicos, espera diez segundos y mide norbanner-settings.exe y
sus procesos WebView2 (no confundas los de otros programas). Cierra esa ventana
y repite con norbanner-native-settings.exe. No midas ambos abiertos a la vez.
Las cifras dependen del equipo y del controlador gráfico. La memoria del shell
principal no se reduce automáticamente al sustituir una aplicación separada.
