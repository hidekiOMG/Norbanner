# Mewon's: actualizaciones y Ajustes originales

La rama de prueba conserva Tauri, la interfaz original y el escritorio 0.2.10. El paquete portable actualiza únicamente Ajustes: no toca ni detiene norbanner.exe, ni el guardián, ni las preferencias. Descomprime en otra carpeta, cierra Ajustes y usa Install-MewonsSettingsTest.ps1 -InstallDir <instalación>. No fuerza el cierre de procesos. Si está ocupado, reinicia Windows, sin abrir Ajustes.

## Canal público
La prueba no realiza actualizaciones automáticas. Para habilitar el canal del instalador público, genera las claves de firma Tauri propias del proyecto y conserva la privada fuera del repositorio. Configura la variable MEWONS_UPDATE_PUBLIC_KEY y los secretos TAURI_SIGNING_PRIVATE_KEY y, si corresponde, TAURI_SIGNING_PRIVATE_KEY_PASSWORD en GitHub. No compartas la privada en el chat. El workflow de release valida la firma antes de publicar latest.json en este mismo repositorio. La firma Authenticode de Windows sigue siendo independiente.

El proceso de actualización sólo se inicia cuando se necesita, no se instala un servicio adicional. La instalación pública conserva una copia de los dos ejecutables y la configuración en %APPDATA%/Norbanner/update-recovery con un marcador complete; la reparación posterior a una instalación interrumpida aún requiere una operación de recuperación manual. No debe confundirse con una reversión automática del instalador. No publiques un release sin probar instalación, actualización, cierre y recuperación en una máquina Windows separada.

## Cristal
Los fondos estáticos se suben una vez a WebGL y se cambia su posición según los eventos de movimiento. El renderizado se limita durante el arrastre, se para al minimizar y en reposo, y se recalibra al terminar el movimiento o cambiar de pantalla. Para vídeo o si no existe WebGL se conserva el desenfoque nativo. No se captura continuamente el escritorio ni se reinstala el ejecutable experimental.
