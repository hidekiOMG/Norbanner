# Mewon's — Ajustes nativos V2
Este paquete actualiza solo la aplicación de Ajustes. El escritorio, la barra,
el guardián y las tres animaciones de inicio/salida no se reemplazan.

Incluye la portada de Fondos con los seis originales de Mewon's, vista previa
del fondo, paleta, selector de archivos, vídeo/GIF, carpeta y 86 controles;
la ventana conserva el arrastre DirectComposition nativo. El efecto cristal
usa una única capa refractiva y tarjetas translúcidas, sin repetir el fondo
en cada fila. Esta compilación no abre un motor WebView2 al inicio.

## Instalación reversible
- Cierra las ventanas de Ajustes (clásica y experimental) antes de copiar.
  No detengas ni reinicies el escritorio.
- Conserva `norbanner-settings.exe` original como
  `norbanner-settings-legacy.exe` en la misma carpeta de instalación.
- Copia el nuevo `norbanner-native-settings.exe` con el nombre
  `norbanner-settings.exe`. De esta forma los accesos existentes abren la
  nueva versión sin reemplazar norbanner.exe.
- El antiguo ejecutable experimental independiente ya no hace falta.
- Para volver, cierra Ajustes y restaura el respaldo con su nombre original.

El gestor de plugins y algunas opciones avanzadas siguen en el respaldo,
accesible desde Plugins o Acerca de. Al abrirlo se oculta y cierra la ventana
nativa, y si está abierto el acceso normal enfoca el respaldo. No se promete
una migración integral de las funciones avanzadas en esta prueba. Se conservan
también las entradas de actualización de la aplicación original.
